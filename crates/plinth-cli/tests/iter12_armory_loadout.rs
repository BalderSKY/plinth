use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use plinth_adapters::ProjectionEngine;
use plinth_core::{EnvManifest, McpServerSpec, ProfileSpec};
use plinth_guard::start_drift_guard;
use plinth_server::{build_router, AppState};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

fn bin_path() -> &'static str {
    env!("CARGO_BIN_EXE_plinth")
}

fn base_mcp_spec() -> McpServerSpec {
    McpServerSpec {
        enabled: true,
        transport: None,
        command: None,
        args: vec![],
        cwd: None,
        url: None,
        headers: BTreeMap::new(),
        timeout_secs: None,
        env: BTreeMap::new(),
        env_vars: vec![],
        enabled_tools: vec![],
        disabled_tools: vec![],
        harnesses: vec![
            "claude".into(),
            "codex".into(),
            "antigravity".into(),
            "omp".into(),
        ],
    }
}

async fn http_req(addr: std::net::SocketAddr, method: &str, path: &str, body: &str) -> (u16, Value) {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let req = format!(
        "{} {} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        method,
        path,
        body.len(),
        body
    );
    s.write_all(req.as_bytes()).await.unwrap();
    let mut resp = String::new();
    s.read_to_string(&mut resp).await.unwrap();
    let status = resp
        .lines()
        .next()
        .unwrap_or("")
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse::<u16>().ok())
        .unwrap_or(0);
    let resp_body = resp
        .split_once("\r\n\r\n")
        .map(|(_, b)| b)
        .unwrap_or("");
    let json_val = serde_json::from_str(resp_body)
        .unwrap_or_else(|_| json!({ "raw": resp_body }));
    (status, json_val)
}

struct WsClient {
    stream: TcpStream,
    buf: Vec<u8>,
}

impl WsClient {
    async fn connect(addr: std::net::SocketAddr, path: &str) -> Self {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        let req = format!(
            "GET {} HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n",
            path
        );
        stream.write_all(req.as_bytes()).await.unwrap();

        let mut buf = Vec::new();
        let mut tmp = [0u8; 1024];
        let hdr_end = loop {
            let n = stream.read(&mut tmp).await.unwrap();
            assert!(n > 0, "EOF during websocket handshake");
            buf.extend_from_slice(&tmp[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos;
            }
        };
        let hdr_str = String::from_utf8_lossy(&buf[..hdr_end]);
        assert!(
            hdr_str.starts_with("HTTP/1.1 101"),
            "expected 101 Switching Protocols, got:\n{}",
            hdr_str
        );
        buf.drain(..hdr_end + 4);
        Self { stream, buf }
    }

    async fn read_exact_n(&mut self, n: usize) -> Vec<u8> {
        let mut tmp = [0u8; 1024];
        while self.buf.len() < n {
            let read = self.stream.read(&mut tmp).await.unwrap();
            assert!(read > 0, "unexpected websocket EOF");
            self.buf.extend_from_slice(&tmp[..read]);
        }
        self.buf.drain(..n).collect()
    }

    async fn next_json_frame(&mut self) -> Value {
        loop {
            let hdr = self.read_exact_n(2).await;
            let opcode = hdr[0] & 0x0f;
            let masked = (hdr[1] & 0x80) != 0;
            let len_code = hdr[1] & 0x7f;
            let len: usize = match len_code {
                126 => {
                    let b = self.read_exact_n(2).await;
                    u16::from_be_bytes([b[0], b[1]]) as usize
                }
                127 => {
                    let b = self.read_exact_n(8).await;
                    u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]) as usize
                }
                n => n as usize,
            };
            let mask = if masked {
                Some(self.read_exact_n(4).await)
            } else {
                None
            };
            let mut payload = self.read_exact_n(len).await;
            if let Some(m) = mask {
                for (i, byte) in payload.iter_mut().enumerate() {
                    *byte ^= m[i % 4];
                }
            }
            match opcode {
                0x8 => panic!("websocket closed before expected event"),
                0x9 => {
                    // Reply to Ping with masked empty Pong
                    let _ = self.stream.write_all(&[0x8a, 0x80, 0, 0, 0, 0]).await;
                }
                0x1 => {
                    return serde_json::from_slice(&payload).unwrap();
                }
                _ => {}
            }
        }
    }
}

struct McpClient {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    stdout: BufReader<std::process::ChildStdout>,
    next_id: u64,
}

impl McpClient {
    fn spawn(home: &Path) -> Self {
        let mut child = Command::new(bin_path())
            .arg("--home")
            .arg(home)
            .arg("mcp-serve")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn plinth mcp-serve");
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            stdin,
            stdout,
            next_id: 1,
        }
    }

    fn call(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let req = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        });
        writeln!(self.stdin, "{}", req).unwrap();
        self.stdin.flush().unwrap();

        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        serde_json::from_str(line.trim()).unwrap()
    }

    fn call_tool(&mut self, name: &str, arguments: Value) -> (bool, Value) {
        let resp = self.call(
            "tools/call",
            json!({
                "name": name,
                "arguments": arguments
            }),
        );
        let res = &resp["result"];
        let is_err = res["isError"].as_bool().unwrap_or(false);
        let txt = res["content"][0]["text"].as_str().unwrap_or("{}");
        let parsed: Value = serde_json::from_str(txt).unwrap_or_else(|_| json!({ "raw": txt }));
        (is_err, parsed)
    }
}

impl Drop for McpClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn write_skill(home: &Path, name: &str, desc: &str) {
    let dir = home.join(".agents/skills").join(name);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {}\ndescription: {}\n---\n# {}\nBody content.\n", name, desc, name),
    )
    .unwrap();
}

async fn spawn_test_server(
    home: &Path,
    manifest: EnvManifest,
) -> (std::net::SocketAddr, Arc<AppState>, tokio::task::JoinHandle<()>) {
    let data = home.join(".plinth");
    let manifest_path = data.join("env.toml");
    manifest.save(&manifest_path).unwrap();

    let engine = Arc::new(ProjectionEngine::new(home.to_path_buf(), &data).unwrap());
    engine.apply(&manifest, "init").unwrap();
    let guard = start_drift_guard(engine.clone(), manifest.clone()).unwrap();

    let state = Arc::new(AppState {
        engine,
        manifest_path,
        manifest: Mutex::new(manifest),
        guard,
    });

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = build_router(state.clone());
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (addr, state, handle)
}

#[tokio::test]
async fn iter12_loadout_detects_sealed_locked_drifted_corrupted_and_unseals_cleanly() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();

    // Clean mock MCP binary so codegraph & plinth resolve cleanly
    let clean_bin = home.join("bin/clean_mcp.sh");
    fs::create_dir_all(clean_bin.parent().unwrap()).unwrap();
    fs::write(
        &clean_bin,
        "#!/bin/bash\nread -r line\necho '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocolVersion\":\"2024-11-05\",\"serverInfo\":{\"name\":\"mock\",\"version\":\"1.0\"}}}'\n",
    )
    .unwrap();
    fs::set_permissions(&clean_bin, fs::Permissions::from_mode(0o755)).unwrap();

    // Polluted binary to also verify ?probe=true detects `corrupted`
    let polluted_bin = home.join("bin/polluted_mcp.sh");
    fs::write(
        &polluted_bin,
        "#!/bin/bash\nread -r line\necho 'WARNING: stdout banner'\necho '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"serverInfo\":{\"name\":\"dirty\"}}}'\n",
    )
    .unwrap();
    fs::set_permissions(&polluted_bin, fs::Permissions::from_mode(0o755)).unwrap();

    let mut m = EnvManifest::default();

    let mut codegraph = base_mcp_spec();
    codegraph.command = Some(clean_bin.to_string_lossy().to_string());
    codegraph.args = vec!["--profile".into(), "graph".into(), "--graph-only".into()];
    codegraph.enabled_tools = vec!["codegraph_symbol_search".into(), "codegraph_get_callers".into()];
    m.mcp_servers.insert("codegraph".into(), codegraph);

    let mut plinth = base_mcp_spec();
    plinth.command = Some(clean_bin.to_string_lossy().to_string());
    plinth.args = vec!["mcp-serve".into()];
    m.mcp_servers.insert("plinth".into(), plinth);

    let mut dirty = base_mcp_spec();
    dirty.command = Some(polluted_bin.to_string_lossy().to_string());
    dirty.harnesses = vec!["claude".into()];
    m.mcp_servers.insert("dirty_mcp".into(), dirty);

    let mut missing = base_mcp_spec();
    missing.command = Some("/nonexistent/missing-mcp-bin".into());
    missing.env.insert("TOK".into(), "${env:PLINTH_TEST_UNSET_987}".into());
    missing.harnesses = vec!["claude".into()];
    m.mcp_servers.insert("broken_mcp".into(), missing);

    let (addr, state, srv) = spawn_test_server(home, m).await;

    // Pause guard while tampering ~/.claude.json so drift remains observable
    state.guard.pause(None);
    fs::write(home.join(".claude.json"), r#"{"mcpServers":{"rogue":{"command":"x"}}}"#).unwrap();

    // 1. GET /api/loadout?probe=true checks sealed, locked, drifted, corrupted, missing_binary, missing_env
    let (code, loadout) = http_req(addr, "GET", "/api/loadout?probe=true", "").await;
    assert_eq!(code, 200, "loadout failed: {}", loadout);
    assert_eq!(loadout["active_profile"], "default");

    let weapons = loadout["slots"]["weapons"].as_array().unwrap();
    let cg = weapons.iter().find(|w| w["name"] == "codegraph").unwrap();
    let cg_effects: Vec<&str> = cg["status_effects"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(cg_effects.contains(&"sealed"), "expected sealed on codegraph: {:?}", cg_effects);
    assert!(cg_effects.contains(&"drifted"), "expected drifted on codegraph: {:?}", cg_effects);
    let seal_detail = cg["seal_detail"].as_str().unwrap();
    assert!(seal_detail.contains("--graph-only"));
    assert!(seal_detail.contains("--profile graph"));
    assert!(seal_detail.contains("enabled_tools"));

    let sub = weapons.iter().find(|w| w["name"] == "plinth").unwrap();
    let sub_effects: Vec<&str> = sub["status_effects"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert_eq!(sub["locked"], true);
    assert!(sub_effects.contains(&"locked"), "expected locked on plinth: {:?}", sub_effects);

    let dm = weapons.iter().find(|w| w["name"] == "dirty_mcp").unwrap();
    let dm_effects: Vec<&str> = dm["status_effects"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(dm_effects.contains(&"corrupted"), "expected corrupted on stdout-polluted dirty_mcp: {:?}", dm_effects);

    let bm = weapons.iter().find(|w| w["name"] == "broken_mcp").unwrap();
    let bm_effects: Vec<&str> = bm["status_effects"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(bm_effects.contains(&"missing_binary"), "expected missing_binary: {:?}", bm_effects);
    assert!(bm_effects.contains(&"missing_env"), "expected missing_env: {:?}", bm_effects);

    let harnesses = loadout["slots"]["harnesses"].as_array().unwrap();
    let claude_slot = harnesses.iter().find(|h| h["harness"] == "claude").unwrap();
    assert_eq!(claude_slot["status"], "drifted");
    assert!(claude_slot["drifted_count"].as_u64().unwrap() >= 1);

    // Chassis modules present and active (drift_guard paused right now)
    let chassis = loadout["slots"]["chassis"].as_array().unwrap();
    assert_eq!(chassis.len(), 4);
    assert_eq!(
        chassis.iter().find(|c| c["id"] == "cas_store").unwrap()["active"],
        true
    );
    assert_eq!(
        chassis.iter().find(|c| c["id"] == "drift_guard").unwrap()["active"],
        false
    );

    // 2. POST /api/loadout/unseal/codegraph removes all seals, creates snapshot, heals drift
    state.guard.resume();
    let snap_before = loadout["latest_snapshot_id"].as_str().map(String::from);
    let (code, unsealed) = http_req(addr, "POST", "/api/loadout/unseal/codegraph", "{}").await;
    assert_eq!(code, 200, "unseal failed: {}", unsealed);

    let snap_after = unsealed["latest_snapshot_id"].as_str().map(String::from);
    assert!(snap_after.is_some());
    assert_ne!(snap_before, snap_after, "unseal must create a pre-apply snapshot");

    // Subsequent GET /api/loadout has zero `sealed` on codegraph and 0 drifted
    let (code, after_get) = http_req(addr, "GET", "/api/loadout", "").await;
    assert_eq!(code, 200);
    let cg_after = after_get["slots"]["weapons"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["name"] == "codegraph")
        .unwrap();
    let cg_after_effects: Vec<&str> = cg_after["status_effects"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(
        !cg_after_effects.contains(&"sealed"),
        "codegraph still has sealed effect: {:?}",
        cg_after_effects
    );
    assert!(cg_after["seal_detail"].is_null());
    assert!(cg_after["enabled_tools"].as_array().unwrap().is_empty());
    assert!(cg_after["disabled_tools"].as_array().unwrap().is_empty());
    let cg_args: Vec<&str> = cg_after["args"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert_eq!(cg_args, vec!["--profile", "all"]);

    for hs in after_get["slots"]["harnesses"].as_array().unwrap() {
        assert_eq!(
            hs["drifted_count"].as_u64().unwrap(),
            0,
            "harness {} still drifted: {}",
            hs["harness"],
            hs
        );
    }

    // 404 on unknown server unseal
    let (code, _) = http_req(addr, "POST", "/api/loadout/unseal/does_not_exist", "{}").await;
    assert_eq!(code, 404);

    state.guard.stop();
    srv.abort();
}

#[tokio::test]
async fn iter12_loadout_skill_toggle_updates_weight_and_persists() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();

    write_skill(home, "alpha-skill", "Compact helper skill description for testing.");
    write_skill(
        home,
        "heavy-shader",
        &"Detailed 3D WebGL shader guidance repeated for token budget testing. ".repeat(8),
    );

    let mut m = EnvManifest::default();
    let mut srv_spec = base_mcp_spec();
    srv_spec.command = Some("/usr/bin/echo".into());
    srv_spec.harnesses = vec!["claude".into()];
    m.mcp_servers.insert("echo_mcp".into(), srv_spec);

    let (addr, state, srv) = spawn_test_server(home, m).await;

    let (code, initial) = http_req(addr, "GET", "/api/loadout", "").await;
    assert_eq!(code, 200);
    assert_eq!(initial["weight"]["total_skill_count"], 2);
    assert_eq!(initial["weight"]["active_skill_count"], 2);
    let init_tokens = initial["weight"]["used_tokens"].as_u64().unwrap();
    let heavy_tok = initial["slots"]["chips"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "heavy-shader")
        .unwrap()["est_tokens"]
        .as_u64()
        .unwrap();
    assert!(heavy_tok > 20);

    // Disable heavy-shader
    let (code, disabled_view) = http_req(
        addr,
        "POST",
        "/api/loadout/skill",
        r#"{"skill":"heavy-shader","enabled":false}"#,
    )
    .await;
    assert_eq!(code, 200, "disable skill failed: {}", disabled_view);
    assert_eq!(disabled_view["weight"]["active_skill_count"], 1);
    assert_eq!(disabled_view["weight"]["total_skill_count"], 2);
    assert_eq!(
        disabled_view["weight"]["used_tokens"].as_u64().unwrap(),
        init_tokens - heavy_tok
    );
    let heavy_chip = disabled_view["slots"]["chips"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "heavy-shader")
        .unwrap();
    assert_eq!(heavy_chip["equipped"], false);

    // Re-enable heavy-shader
    let (code, enabled_view) = http_req(
        addr,
        "POST",
        "/api/loadout/skill",
        r#"{"skill":"heavy-shader","enabled":true}"#,
    )
    .await;
    assert_eq!(code, 200, "enable skill failed: {}", enabled_view);
    assert_eq!(enabled_view["weight"]["active_skill_count"], 2);
    assert_eq!(enabled_view["weight"]["used_tokens"].as_u64().unwrap(), init_tokens);
    let heavy_chip_on = enabled_view["slots"]["chips"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "heavy-shader")
        .unwrap();
    assert_eq!(heavy_chip_on["equipped"], true);

    state.guard.stop();
    srv.abort();
}

#[tokio::test]
async fn iter12_live_websocket_sync_and_external_mcp_serve_visibility() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();

    let mut m = EnvManifest::default();
    let mut sub = base_mcp_spec();
    sub.command = Some("/usr/bin/echo".into());
    sub.harnesses = vec!["claude".into(), "codex".into()];
    m.mcp_servers.insert("plinth".into(), sub);
    m.profiles.insert(
        "lean".into(),
        ProfileSpec {
            description: Some("Minimal loadout".into()),
            inherit_global_mcp: false,
            mcp_servers: Some(vec!["plinth".into()]),
            ..Default::default()
        },
    );

    let (addr, state, srv) = spawn_test_server(home, m).await;

    // Connect live WebSocket client to /ws/events
    let mut ws = WsClient::connect(addr, "/ws/events").await;

    // External `plinth mcp-serve` process writes a new MCP server (`context7`)
    let mut mcp = McpClient::spawn(home);
    let init = mcp.call(
        "initialize",
        json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": { "name": "armory-test", "version": "1.0" }
        }),
    );
    assert_eq!(init["result"]["serverInfo"]["name"], "plinth");

    let t0 = Instant::now();
    let (is_err, res) = mcp.call_tool(
        "plinth_equip_mcp",
        json!({
            "name": "context7",
            "action": "upsert",
            "transport": "http",
            "url": "https://mcp.context7.com/mcp",
            "harnesses": ["claude", "codex"],
            "persist": true,
            "reason": "test external equip sync"
        }),
    );
    assert!(!is_err, "external mcp-serve equip failed: {}", res);
    assert!(
        res["report"]["snapshot_id"].as_str().is_some(),
        "external mcp-serve must still create its pre-apply snapshot: {}",
        res
    );

    // Live WebSocket must push `loadout_sync` within 500ms
    let ws_ev = tokio::time::timeout(Duration::from_millis(500), async {
        loop {
            let ev = ws.next_json_frame().await;
            if ev["event_type"] == "loadout_sync" {
                return ev;
            }
        }
    })
    .await
    .expect("timed out waiting <500ms for loadout_sync over WebSocket");
    let ws_latency = t0.elapsed();
    assert_eq!(ws_ev["event_type"], "loadout_sync");
    assert!(
        ws_latency < Duration::from_millis(500),
        "expected <500ms WebSocket sync, took {:?}",
        ws_latency
    );

    // Wait past the 150ms manifest-reload reconcile window to ensure guard emits 0 heals
    tokio::time::sleep(Duration::from_millis(200)).await;

    // GET /api/loadout reflects external write immediately
    let (code, loadout) = http_req(addr, "GET", "/api/loadout", "").await;
    assert_eq!(code, 200);
    let weapons = loadout["slots"]["weapons"].as_array().unwrap();
    let c7 = weapons
        .iter()
        .find(|w| w["name"] == "context7")
        .expect("context7 should appear in GET /api/loadout after external mcp-serve equip");
    assert_eq!(c7["equipped"], true);
    assert_eq!(c7["transport"], "http");
    assert_eq!(c7["endpoint"], "https://mcp.context7.com/mcp");
    assert_eq!(loadout["weight"]["active_mcp_count"], 2);

    // Verify ProfileSet delta_tokens shows lean saves tokens compared to default
    let sets = loadout["slots"]["sets"].as_array().unwrap();
    let lean_set = sets.iter().find(|s| s["name"] == "lean").unwrap();
    assert_eq!(lean_set["active"], false);
    assert!(lean_set["delta_tokens"].as_i64().unwrap() < 0);

    // Drift guard must NOT have reverted ~/.claude.json
    let claude_json: Value =
        serde_json::from_str(&fs::read_to_string(home.join(".claude.json")).unwrap()).unwrap();
    assert_eq!(
        claude_json["mcpServers"]["context7"]["url"],
        "https://mcp.context7.com/mcp"
    );
    assert_eq!(state.guard.status().total_heals, 0);

    state.guard.stop();
    srv.abort();
}
