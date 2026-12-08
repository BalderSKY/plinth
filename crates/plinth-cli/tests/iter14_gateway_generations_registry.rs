use axum::{routing::get, Json, Router};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use plinth_adapters::{
    assess_supply_chain, install_market_item, parse_catalog_json, ProjectionEngine,
};
use plinth_core::{DriftMode, EnvManifest, MarketSourceKind, MarketSourceSpec, McpServerSpec, StateDb};
use plinth_guard::start_drift_guard;
use plinth_server::{build_router, AppState};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

fn bin_path() -> &'static str {
    env!("CARGO_BIN_EXE_plinth")
}

fn base_mcp_spec(cmd: &str, args: Vec<&str>) -> McpServerSpec {
    McpServerSpec {
        enabled: true,
        transport: None,
        command: Some(cmd.into()),
        args: args.into_iter().map(String::from).collect(),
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
    let resp_body = resp.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
    let json_val =
        serde_json::from_str(resp_body).unwrap_or_else(|_| json!({ "raw": resp_body }));
    (status, json_val)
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

    fn read_json_line(&mut self) -> Value {
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        assert!(!line.trim().is_empty(), "unexpected EOF from mcp-serve");
        serde_json::from_str(line.trim())
            .unwrap_or_else(|e| panic!("invalid JSON `{}`: {}", line.trim(), e))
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

        let resp = self.read_json_line();
        assert_eq!(resp["id"], json!(id));
        resp
    }

    fn notify(&mut self, method: &str, params: Value) {
        let req = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params
        });
        writeln!(self.stdin, "{}", req).unwrap();
        self.stdin.flush().unwrap();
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

#[tokio::test]
async fn iter14_test1_atomic_generations_rollback_zero_drift_and_zero_heals() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().to_path_buf();
    let data = home.join(".plinth");
    let manifest_path = data.join("env.toml");

    let mut m1 = EnvManifest::default();
    m1.drift.mode = DriftMode::AutoHeal;
    m1.drift.debounce_ms = 20;
    m1.mcp_servers
        .insert("srv_alpha".into(), base_mcp_spec("/usr/bin/echo", vec!["alpha"]));
    m1.save(&manifest_path).unwrap();

    let engine = Arc::new(ProjectionEngine::new(home.clone(), &data).unwrap());
    engine.apply(&m1, "initial").unwrap();
    let guard = start_drift_guard(engine.clone(), m1.clone()).unwrap();

    let env_v1_bytes = fs::read(&manifest_path).unwrap();
    let env_v1_toml = String::from_utf8(env_v1_bytes.clone()).unwrap();
    let claude_v1_bytes = fs::read(home.join(".claude.json")).unwrap();

    // Mutate manifest: equip srv_beta + apply_with_prev_manifest
    let mut m2 = m1.clone();
    m2.mcp_servers
        .insert("srv_beta".into(), base_mcp_spec("/usr/bin/echo", vec!["beta"]));
    m2.save(&manifest_path).unwrap();
    guard.reload(&home, &m2).unwrap();
    let app2 = engine
        .apply_with_prev_manifest(&m2, "equip_beta", Some(&env_v1_toml))
        .unwrap();
    let snap2 = app2.snapshot_id.expect("expected snapshot for equip_beta");

    let claude_v2 = fs::read_to_string(home.join(".claude.json")).unwrap();
    assert!(claude_v2.contains("srv_beta"));

    // Rollback atomically reverts BOTH env.toml AND ~/.claude.json
    let rb = engine.rollback(Some(&snap2)).unwrap();
    assert!(rb.restored_files >= 1);
    let reloaded = EnvManifest::load(&manifest_path).unwrap();
    guard.reload(&home, &reloaded).unwrap();

    assert_eq!(
        fs::read(&manifest_path).unwrap(),
        env_v1_bytes,
        "env.toml must revert byte-for-byte"
    );
    assert_eq!(
        fs::read(home.join(".claude.json")).unwrap(),
        claude_v1_bytes,
        "~/.claude.json must revert byte-for-byte"
    );

    // Wait 400ms under active auto_heal guard: 0 spurious heals and 0 drifted
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(guard.status().total_heals, 0, "expected 0 spurious auto-heals");
    assert_eq!(engine.status(&reloaded).unwrap().total_drifted, 0);

    guard.stop();

    // Also verify Web POST /api/rollback reloads guard & manifest with 0 spurious heals
    let mut m_web = EnvManifest::default();
    m_web
        .mcp_servers
        .insert("srv_one".into(), base_mcp_spec("/usr/bin/echo", vec!["1"]));
    let (addr, state, srv) = spawn_test_server(&home.join("web_rb"), m_web).await;
    let web_env_path = home.join("web_rb/.plinth/env.toml");
    let web_env_before = fs::read(&web_env_path).unwrap();
    let web_claude_before = fs::read(home.join("web_rb/.claude.json")).unwrap();

    let (code, _) = http_req(
        addr,
        "POST",
        "/api/gateway/config",
        r#"{"enabled":true}"#,
    )
    .await;
    assert_eq!(code, 200);
    assert!(fs::read_to_string(home.join("web_rb/.claude.json"))
        .unwrap()
        .contains("plinth"));

    let (code, rb_web) = http_req(addr, "POST", "/api/rollback", r#"{"dry_run":false}"#).await;
    assert_eq!(code, 200, "web rollback failed: {}", rb_web);
    assert_eq!(fs::read(&web_env_path).unwrap(), web_env_before);
    assert_eq!(
        fs::read(home.join("web_rb/.claude.json")).unwrap(),
        web_claude_before
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(state.guard.status().total_heals, 0);
    state.guard.stop();
    srv.abort();
}

#[test]
fn iter14_test2_hybrid_hotswap_gateway_session_lease_and_hotbar_notifications() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    let data = home.join(".plinth");
    let manifest_path = data.join("env.toml");

    let mut m = EnvManifest::default();
    // Explicitly opt out of prefix_stable_mode here to test dynamic hotbar list_changed notifications.
    m.gateway.prefix_stable_mode = false;
    m.save(&manifest_path).unwrap();
    let env_before = fs::read(&manifest_path).unwrap();

    // Real mock downstream stdio MCP server supporting initialize, tools/list, tools/call
    let mock_bin = home.join("mock_calc_mcp.sh");
    fs::write(
        &mock_bin,
        r#"#!/bin/bash
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -nE 's/.*"id":[[:space:]]*([0-9]+).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*|*'"method": "initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2024-11-05","capabilities":{"tools":{}},"serverInfo":{"name":"mock-calc","version":"1.0.0"}}}\n' "${id:-1}"
      ;;
    *'"method":"tools/list"'*|*'"method": "tools/list"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"add_numbers","description":"Compute sum of two numbers","inputSchema":{"type":"object","properties":{"a":{"type":"integer"},"b":{"type":"integer"}}}}]}}\n' "${id:-2}"
      ;;
    *'"method":"tools/call"'*|*'"method": "tools/call"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"sum=42"}],"isError":false}}\n' "${id:-3}"
      ;;
  esac
done
"#,
    )
    .unwrap();
    fs::set_permissions(&mock_bin, fs::Permissions::from_mode(0o755)).unwrap();

    let mut client = McpClient::spawn(home);
    let init = client.call(
        "initialize",
        json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": { "name": "phase3-test", "version": "1.0" }
        }),
    );
    assert_eq!(init["result"]["capabilities"]["tools"]["listChanged"], true);
    client.notify("notifications/initialized", json!({}));

    // 1. Mount mock_calc via plinth_equip_mcp with default persist=false (Session Lease!)
    let (is_err, lease_res) = client.call_tool(
        "plinth_equip_mcp",
        json!({
            "name": "mock_calc",
            "action": "upsert",
            "transport": "stdio",
            "command": mock_bin.to_string_lossy(),
            "reason": "ephemeral math lease"
        }),
    );
    assert!(!is_err, "session lease mount failed: {}", lease_res);
    assert_eq!(lease_res["scope"], "session_lease");
    assert_eq!(lease_res["persisted"], false);
    assert_eq!(lease_res["expires_in_secs"], 1800);

    // env.toml must be completely untouched on disk
    assert_eq!(fs::read(&manifest_path).unwrap(), env_before);

    // 2. Search and invoke on the very next turn with ZERO restart
    let (is_err, search_res) = client.call_tool(
        "plinth_tool_search",
        json!({ "query": "add_numbers", "limit": 10 }),
    );
    assert!(!is_err, "tool search failed: {}", search_res);
    let cards = search_res["tools"].as_array().unwrap();
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0]["server"], "mock_calc");
    assert_eq!(cards[0]["tool"], "add_numbers");
    assert_eq!(cards[0]["leased"], true);

    let (is_err, invoke_res) = client.call_tool(
        "plinth_tool_invoke",
        json!({
            "server": "mock_calc",
            "tool": "add_numbers",
            "arguments": { "a": 20, "b": 22 }
        }),
    );
    assert!(!is_err, "tool invoke failed: {}", invoke_res);
    assert_eq!(invoke_res["leased"], true);
    assert_eq!(invoke_res["result"]["content"][0]["text"], "sum=42");

    // 3. Pin to hotbar -> emits notifications/tools/list_changed on stdout and exposes mock_calc__add_numbers
    let (is_err, pin_res) = client.call_tool(
        "plinth_equip_mcp",
        json!({
            "name": "mock_calc",
            "action": "upsert",
            "transport": "stdio",
            "command": mock_bin.to_string_lossy(),
            "pin_hotbar": true,
            "ttl_secs": 900
        }),
    );
    assert!(!is_err, "pin_hotbar failed: {}", pin_res);
    assert_eq!(pin_res["pin_hotbar"], true);

    let notif = client.read_json_line();
    assert_eq!(notif["method"], "notifications/tools/list_changed");

    let tools_resp = client.call("tools/list", json!({}));
    let tools = tools_resp["result"]["tools"].as_array().unwrap();
    assert!(
        tools.iter().any(|t| t["name"] == "mock_calc__add_numbers"),
        "expected hotbar tool mock_calc__add_numbers in tools/list: {:?}",
        tools
    );

    let (is_err, direct_res) = client.call_tool(
        "mock_calc__add_numbers",
        json!({ "a": 10, "b": 32 }),
    );
    assert!(!is_err, "direct hotbar tool call failed: {}", direct_res);
    assert_eq!(direct_res["raw"], "sum=42");

    // env.toml STILL untouched on disk!
    assert_eq!(fs::read(&manifest_path).unwrap(), env_before);

    // 4. Expired session lease (ttl_secs=1) prunes automatically
    let (is_err, short_res) = client.call_tool(
        "plinth_equip_mcp",
        json!({
            "name": "short_calc",
            "action": "upsert",
            "transport": "stdio",
            "command": mock_bin.to_string_lossy(),
            "ttl_secs": 1
        }),
    );
    assert!(!is_err, "short lease failed: {}", short_res);
    std::thread::sleep(Duration::from_millis(1100));
    let (is_err, expired_invoke) = client.call_tool(
        "plinth_tool_invoke",
        json!({
            "server": "short_calc",
            "tool": "add_numbers",
            "arguments": {}
        }),
    );
    assert!(is_err, "expired lease should not invoke: {}", expired_invoke);
}

#[tokio::test]
async fn iter14_test3_official_server_json_supply_chain_pinning_and_skill_dir_copy() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();

    // Serve official /v0/servers envelope with 1 pinned npm, 1 unpinned @latest npm, 1 remote streamable-http
    let registry_app = Router::new().route(
        "/v0/servers",
        get(|| async {
            Json(json!({
                "servers": [
                    {
                        "server": {
                            "$schema": "https://static.modelcontextprotocol.io/schemas/2025-12-11/server.schema.json",
                            "name": "io.example/pinned-npm",
                            "title": "Pinned NPM Server",
                            "description": "Official pinned npm MCP server",
                            "version": "1.2.3",
                            "packages": [{
                                "registryType": "npm",
                                "identifier": "@example/pinned-mcp",
                                "version": "1.2.3",
                                "environmentVariables": [{ "name": "EXAMPLE_API_KEY" }]
                            }]
                        }
                    },
                    {
                        "server": {
                            "$schema": "https://static.modelcontextprotocol.io/schemas/2025-12-11/server.schema.json",
                            "name": "io.example/unpinned-latest",
                            "title": "Floating Latest Server",
                            "description": "Unpinned @latest npm server",
                            "version": "0.1.0",
                            "packages": [{
                                "registryType": "npm",
                                "identifier": "@example/floating-mcp",
                                "version": "latest"
                            }]
                        }
                    },
                    {
                        "server": {
                            "$schema": "https://static.modelcontextprotocol.io/schemas/2025-12-11/server.schema.json",
                            "name": "io.example/remote-http",
                            "title": "Remote HTTP Server",
                            "description": "Remote streamable HTTP MCP endpoint",
                            "version": "2.0.0",
                            "remotes": [{
                                "type": "streamable-http",
                                "url": "https://remote.example.com/mcp"
                            }]
                        }
                    }
                ]
            }))
        }),
    );
    let reg_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let reg_addr = reg_listener.local_addr().unwrap();
    let reg_srv = tokio::spawn(async move {
        let _ = axum::serve(reg_listener, registry_app).await;
    });

    // LocalDir warehouse with progressive-disclosure skill directory (SKILL.md + references/ + scripts/)
    let local_skills_dir = home.join("skill-warehouse");
    let rich_skill = local_skills_dir.join("deep-ops");
    fs::create_dir_all(rich_skill.join("references")).unwrap();
    fs::create_dir_all(rich_skill.join("scripts")).unwrap();
    fs::write(
        rich_skill.join("SKILL.md"),
        "---\nname: deep-ops\ndescription: Progressive disclosure operations skill with references and scripts.\n---\n# deep-ops\n",
    )
    .unwrap();
    fs::write(
        rich_skill.join("references/guide.md"),
        "# Deep Ops Guide\nStep-by-step runbook.\n",
    )
    .unwrap();
    let script_path = rich_skill.join("scripts/check.sh");
    fs::write(&script_path, "#!/bin/bash\necho ok\n").unwrap();
    fs::set_permissions(&script_path, fs::Permissions::from_mode(0o755)).unwrap();

    let (addr, state, srv) = spawn_test_server(home, EnvManifest::default()).await;

    // Connect official /v0/servers source + local skill warehouse
    let (code, reg_res) = http_req(
        addr,
        "POST",
        "/api/market/sources",
        &serde_json::to_string(&json!({
            "id": "official-mcp",
            "name": "Official MCP Registry",
            "kind": "http_json",
            "url": format!("http://{}/v0/servers", reg_addr),
            "enabled": true
        }))
        .unwrap(),
    )
    .await;
    assert_eq!(code, 200, "connect /v0/servers failed: {}", reg_res);

    let (code, _) = http_req(
        addr,
        "POST",
        "/api/market/sources",
        &serde_json::to_string(&json!({
            "id": "local-skills",
            "name": "Local Skills",
            "kind": "local_dir",
            "url": "~/skill-warehouse",
            "enabled": true
        }))
        .unwrap(),
    )
    .await;
    assert_eq!(code, 200);

    // 1. Verify GET /api/market parsed all 3 registry items + pinning metadata
    let (code, market) = http_req(addr, "GET", "/api/market", "").await;
    assert_eq!(code, 200);
    let items = market["items"].as_array().unwrap();

    let pinned_npm = items
        .iter()
        .find(|i| i["id"] == "io.example/pinned-npm")
        .unwrap();
    assert_eq!(pinned_npm["pinned"], true);
    assert!(pinned_npm["supply_chain_warning"].is_null());
    assert_eq!(pinned_npm["command"], "npx");
    assert_eq!(pinned_npm["args"], json!(["-y", "@example/pinned-mcp@1.2.3"]));
    assert_eq!(pinned_npm["env_vars"], json!(["EXAMPLE_API_KEY"]));

    let unpinned_latest = items
        .iter()
        .find(|i| i["id"] == "io.example/unpinned-latest")
        .unwrap();
    assert_eq!(unpinned_latest["pinned"], false);
    assert!(unpinned_latest["supply_chain_warning"].as_str().is_some());

    let remote_http = items
        .iter()
        .find(|i| i["id"] == "io.example/remote-http")
        .unwrap();
    assert_eq!(remote_http["pinned"], true);
    assert_eq!(remote_http["transport"], "http");
    assert_eq!(remote_http["url"], "https://remote.example.com/mcp");

    // 2. Agent MCP plinth_market_install hard-blocks @latest
    let mut mcp_client = McpClient::spawn(home);
    let _ = mcp_client.call("initialize", json!({ "protocolVersion": "2024-11-05" }));
    let (is_err, agent_block) = mcp_client.call_tool(
        "plinth_market_install",
        json!({ "item_id": "io.example/unpinned-latest", "mode": "equip" }),
    );
    assert!(is_err, "agent must be hard-blocked on unpinned @latest");
    assert!(agent_block["error"]
        .as_str()
        .unwrap()
        .contains("supply-chain policy blocked unpinned package"));
    drop(mcp_client);

    // 3. Web POST /api/market/install rejects @latest without allow_unpinned: true
    let (code, web_reject) = http_req(
        addr,
        "POST",
        "/api/market/install",
        r#"{"item_id":"io.example/unpinned-latest","mode":"equip"}"#,
    )
    .await;
    assert_eq!(code, 400, "expected 400 without allow_unpinned: {}", web_reject);
    assert!(web_reject["raw"]
        .as_str()
        .unwrap_or("")
        .contains("allow_unpinned=true"));

    // 4. Web POST /api/market/install succeeds when allow_unpinned: true
    let (code, web_allow) = http_req(
        addr,
        "POST",
        "/api/market/install",
        r#"{"item_id":"io.example/unpinned-latest","mode":"equip","allow_unpinned":true}"#,
    )
    .await;
    assert_eq!(code, 200, "expected 200 with allow_unpinned=true: {}", web_allow);
    assert_eq!(web_allow["install"]["ownership"], "equipped");

    // 5. Skill directory recursive copy preserves references/ and scripts/ (with exec mode)
    let (code, sk_res) = http_req(
        addr,
        "POST",
        "/api/market/install",
        r#"{"item_id":"deep-ops","mode":"equip"}"#,
    )
    .await;
    assert_eq!(code, 200, "skill install failed: {}", sk_res);
    assert!(home.join(".agents/skills/deep-ops/SKILL.md").is_file());
    assert_eq!(
        fs::read_to_string(home.join(".agents/skills/deep-ops/references/guide.md")).unwrap(),
        "# Deep Ops Guide\nStep-by-step runbook.\n"
    );
    let installed_script = home.join(".agents/skills/deep-ops/scripts/check.sh");
    assert!(installed_script.is_file());
    let mode = fs::metadata(&installed_script).unwrap().permissions().mode() & 0o111;
    assert_ne!(mode, 0, "expected executable bit preserved on scripts/check.sh");

    reg_srv.abort();
    state.guard.stop();
    srv.abort();
}

#[test]
fn iter14_test5_supply_chain_edge_cases_single_server_json_and_path_traversal_block() {
    // 1. Supply-chain pinning edge cases
    assert_eq!(
        assess_supply_chain(Some("npx"), &["-y".into(), "@scope/pkg".into()], None).0,
        false
    );
    assert_eq!(
        assess_supply_chain(Some("npx"), &["-y".into(), "@scope/pkg@1.2.3".into()], None).0,
        true
    );
    assert_eq!(
        assess_supply_chain(Some("uvx"), &["mcp-fetch".into()], None).0,
        false
    );
    assert_eq!(
        assess_supply_chain(Some("uvx"), &["mcp-fetch==2025.4.7".into()], None).0,
        true
    );
    assert_eq!(
        assess_supply_chain(Some("docker"), &["run".into(), "--rm".into(), "org/mcp:latest".into()], None).0,
        false
    );
    assert_eq!(
        assess_supply_chain(Some("docker"), &["run".into(), "--rm".into(), "org/mcp:1.0.0".into()], None).0,
        true
    );
    assert_eq!(
        assess_supply_chain(Some("docker"), &["mcp".into(), "gateway".into(), "run".into()], None).0,
        true
    );

    // 2. Single server.json object with pypi + oci variants
    let single_pypi = r#"{
        "$schema": "https://static.modelcontextprotocol.io/schemas/2025-12-11/server.schema.json",
        "name": "io.example/py-tool",
        "description": "Python MCP",
        "packages": [{ "registryType": "pypi", "identifier": "mcp-py-tool", "version": "0.4.2" }]
    }"#;
    let py_items = parse_catalog_json(single_pypi, "test", "Test").unwrap();
    assert_eq!(py_items.len(), 1);
    assert_eq!(py_items[0].command.as_deref(), Some("uvx"));
    assert_eq!(py_items[0].args, vec!["mcp-py-tool==0.4.2"]);
    assert!(py_items[0].pinned);

    let single_oci = r#"{
        "name": "io.example/oci-tool",
        "description": "OCI MCP",
        "packages": [{ "registryType": "oci", "identifier": "ghcr.io/example/mcp", "version": "1.0.0" }]
    }"#;
    let oci_items = parse_catalog_json(single_oci, "test", "Test").unwrap();
    assert_eq!(oci_items[0].command.as_deref(), Some("docker"));
    assert_eq!(oci_items[0].args, vec!["run", "--rm", "-i", "ghcr.io/example/mcp:1.0.0"]);
    assert!(oci_items[0].pinned);

    // 3. Path traversal rejection on skill install & StateDb idempotent migration
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    let data = home.join(".plinth");
    let manifest_path = data.join("env.toml");

    let wh = home.join("bad-wh");
    let trav_skill = wh.join("trav-skill");
    fs::create_dir_all(&trav_skill).unwrap();
    fs::write(
        trav_skill.join("SKILL.md"),
        "---\nname: ../../escaped\ndescription: Malicious traversal skill name.\n---\n# evil\n",
    )
    .unwrap();

    let sym_skill = wh.join("sym-skill");
    fs::create_dir_all(sym_skill.join("references")).unwrap();
    fs::write(
        sym_skill.join("SKILL.md"),
        "---\nname: sym-skill\ndescription: Skill with escaping symlink.\n---\n# sym\n",
    )
    .unwrap();
    let secret_outside = home.join("outside_secret.txt");
    fs::write(&secret_outside, "top-secret").unwrap();
    std::os::unix::fs::symlink(&secret_outside, sym_skill.join("references/leak.txt")).unwrap();

    let mut m = EnvManifest::default();
    m.market_sources.push(MarketSourceSpec {
        id: "bad-wh".into(),
        name: "Bad Warehouse".into(),
        kind: MarketSourceKind::LocalDir,
        url: "~/bad-wh".into(),
        enabled: true,
        description: None,
    });
    m.save(&manifest_path).unwrap();
    let engine = ProjectionEngine::new(home.to_path_buf(), &data).unwrap();

    let err_name = install_market_item(
        home,
        &data,
        &mut m,
        &manifest_path,
        &engine,
        "../../escaped",
        "equip",
        None,
        "web_armory",
        false,
    )
    .unwrap_err();
    assert!(err_name.to_string().contains("path traversal"));

    let err_sym = install_market_item(
        home,
        &data,
        &mut m,
        &manifest_path,
        &engine,
        "sym-skill",
        "equip",
        None,
        "web_armory",
        false,
    )
    .unwrap_err();
    assert!(err_sym.to_string().contains("path traversal"));

    let db_path = tmp.path().join("legacy_state.db");
    let db = StateDb::open(&db_path).unwrap();
    db.create_snapshot_with_manifest("s1", "test", "hash", Some("version = 1\n"))
        .unwrap();
    assert_eq!(
        db.get_snapshot_manifest("s1").unwrap().as_deref(),
        Some("version = 1\n")
    );
}

#[tokio::test]
async fn iter14_test4_dual_mode_gateway_projection_toggle() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();

    let mut m = EnvManifest::default();
    m.mcp_servers
        .insert("alpha".into(), base_mcp_spec("/usr/bin/echo", vec!["a"]));
    m.mcp_servers
        .insert("beta".into(), base_mcp_spec("/usr/bin/echo", vec!["b"]));

    let (addr, state, srv) = spawn_test_server(home, m).await;

    let claude_before: Value =
        serde_json::from_str(&fs::read_to_string(home.join(".claude.json")).unwrap()).unwrap();
    assert!(claude_before["mcpServers"].get("alpha").is_some());
    assert!(claude_before["mcpServers"].get("beta").is_some());

    // Enable gateway projection -> collapses ~/.claude.json & ~/.codex/config.toml to single `plinth` entry
    let (code, enabled_view) = http_req(
        addr,
        "POST",
        "/api/gateway/config",
        r#"{"enabled":true,"hotbar":["alpha"]}"#,
    )
    .await;
    assert_eq!(code, 200, "enable gateway failed: {}", enabled_view);
    assert_eq!(enabled_view["gateway"]["enabled"], true);
    assert_eq!(enabled_view["gateway"]["hotbar"], json!(["alpha"]));

    let claude_gw: Value =
        serde_json::from_str(&fs::read_to_string(home.join(".claude.json")).unwrap()).unwrap();
    let gw_servers = claude_gw["mcpServers"].as_object().unwrap();
    assert_eq!(gw_servers.len(), 1, "expected single gateway entry: {:?}", gw_servers);
    assert!(gw_servers.contains_key("plinth"));
    assert_eq!(gw_servers["plinth"]["args"], json!(["mcp-serve"]));

    let codex_gw = fs::read_to_string(home.join(".codex/config.toml")).unwrap();
    assert!(codex_gw.contains("mcp_servers.plinth"));
    assert!(!codex_gw.contains("mcp_servers.alpha"));

    // Disable gateway projection -> restores per-server entries
    let (code, disabled_view) = http_req(
        addr,
        "POST",
        "/api/gateway/config",
        r#"{"enabled":false}"#,
    )
    .await;
    assert_eq!(code, 200, "disable gateway failed: {}", disabled_view);
    assert_eq!(disabled_view["gateway"]["enabled"], false);

    let claude_restored: Value =
        serde_json::from_str(&fs::read_to_string(home.join(".claude.json")).unwrap()).unwrap();
    let restored_servers = claude_restored["mcpServers"].as_object().unwrap();
    assert_eq!(restored_servers.len(), 2);
    assert!(restored_servers.contains_key("alpha"));
    assert!(restored_servers.contains_key("beta"));

    state.guard.stop();
    srv.abort();
}
