use axum::{routing::get, Json, Router};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use plinth_adapters::ProjectionEngine;
use plinth_core::{AgentApiMode, EnvManifest, McpServerSpec};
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

#[tokio::test]
async fn iter13_local_dir_warehouse_discovery_stash_equip_and_delete_source() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();

    // External local warehouse directory inside ~/ext-warehouse (tests `~/` expansion too)
    let ext_dir = home.join("ext-warehouse");
    fs::create_dir_all(ext_dir.join("ops-runbook")).unwrap();
    fs::write(
        ext_dir.join("catalog.json"),
        serde_json::to_string_pretty(&json!({
            "items": [
                {
                    "id": "custom_analytics",
                    "name": "Custom Analytics",
                    "kind": "mcp",
                    "domain": "research",
                    "summary": "Warehouse-backed telemetry query server",
                    "transport": "stdio",
                    "command": "/usr/bin/echo",
                    "args": ["analytics"],
                    "est_tokens": 310,
                    "est_tools": 4,
                    "tags": ["metrics", "telemetry"]
                }
            ]
        }))
        .unwrap(),
    )
    .unwrap();
    fs::write(
        ext_dir.join("ops-runbook/SKILL.md"),
        "---\nname: ops-runbook\ndescription: Standard incident triage and service health checklist for production deployments.\n---\n# ops-runbook\nCheck service health first.\n",
    )
    .unwrap();
    fs::write(
        ext_dir.join("sidecar.mcp.json"),
        r#"{"mcpServers":{"extra_sidecar":{"command":"/usr/bin/echo","args":["sidecar"]}}}"#,
    )
    .unwrap();

    let mut m = EnvManifest::default();
    m.mcp_servers
        .insert("plinth".into(), base_mcp_spec("/usr/bin/echo", vec!["mcp-serve"]));
    let (addr, state, srv) = spawn_test_server(home, m).await;

    // 1. Builtin catalog covers all 5 business domains, >=12 MCPs, >=6 skills, and 5 blueprints
    let (code, market0) = http_req(addr, "GET", "/api/market", "").await;
    assert_eq!(code, 200, "GET /api/market failed: {}", market0);
    let items0 = market0["items"].as_array().unwrap();
    let mcps0 = items0.iter().filter(|i| i["kind"] == "mcp").count();
    let skills0 = items0.iter().filter(|i| i["kind"] == "skill").count();
    assert!(mcps0 >= 12, "expected >=12 curated MCPs, got {}", mcps0);
    assert!(skills0 >= 6, "expected >=6 curated skills, got {}", skills0);
    assert_eq!(market0["blueprints"].as_array().unwrap().len(), 5);
    assert!(items0
        .iter()
        .any(|i| i["id"] == "plinth" && i["source_id"] == "local-warehouse" && i["ownership"] == "equipped"));

    // 2. Connect LocalDir external warehouse via POST /api/market/sources
    let (code, market1) = http_req(
        addr,
        "POST",
        "/api/market/sources",
        &serde_json::to_string(&json!({
            "id": "team-warehouse",
            "name": "Team Warehouse",
            "kind": "local_dir",
            "url": "~/ext-warehouse",
            "enabled": true,
            "description": "Shared local warehouse"
        }))
        .unwrap(),
    )
    .await;
    assert_eq!(code, 200, "POST /api/market/sources failed: {}", market1);

    let sources = market1["sources"].as_array().unwrap();
    let tw = sources.iter().find(|s| s["id"] == "team-warehouse").unwrap();
    assert_eq!(tw["status"], "local");
    assert_eq!(tw["item_count"], 3);

    // Verify GET /api/market discovers catalog.json MCP, auto-discovered SKILL.md, and *.mcp.json
    let (code, filtered) = http_req(addr, "GET", "/api/market?domain=research&q=custom_analytics", "").await;
    assert_eq!(code, 200);
    let f_items = filtered["items"].as_array().unwrap();
    assert_eq!(f_items.len(), 1);
    assert_eq!(f_items[0]["id"], "custom_analytics");
    assert_eq!(f_items[0]["ownership"], "not_owned");

    let (code, market_all) = http_req(addr, "GET", "/api/market", "").await;
    assert_eq!(code, 200);
    let all_items = market_all["items"].as_array().unwrap();
    assert!(all_items.iter().any(|i| i["id"] == "ops-runbook" && i["kind"] == "skill"));
    assert!(all_items.iter().any(|i| i["id"] == "extra_sidecar" && i["kind"] == "mcp"));

    // 3. Stash MCP -> lands in_warehouse, disabled, NOT projected into ~/.claude.json
    let (code, stash_res) = http_req(
        addr,
        "POST",
        "/api/market/install",
        r#"{"item_id":"custom_analytics","mode":"stash"}"#,
    )
    .await;
    assert_eq!(code, 200, "stash custom_analytics failed: {}", stash_res);
    assert_eq!(stash_res["install"]["mode"], "stash");
    assert_eq!(stash_res["install"]["ownership"], "in_warehouse");
    assert_eq!(stash_res["market"]["warehouse"]["stashed_mcps"], 1);
    let claude_after_stash: Value =
        serde_json::from_str(&fs::read_to_string(home.join(".claude.json")).unwrap()).unwrap();
    assert!(claude_after_stash["mcpServers"].get("custom_analytics").is_none());

    // 4. Equip MCP -> transitions to equipped & projected into ~/.claude.json
    let (code, equip_res) = http_req(
        addr,
        "POST",
        "/api/market/install",
        r#"{"item_id":"custom_analytics","mode":"equip"}"#,
    )
    .await;
    assert_eq!(code, 200, "equip custom_analytics failed: {}", equip_res);
    assert_eq!(equip_res["install"]["mode"], "equip");
    assert_eq!(equip_res["install"]["ownership"], "equipped");
    assert!(equip_res["install"]["snapshot_id"].as_str().is_some());
    let claude_after_equip: Value =
        serde_json::from_str(&fs::read_to_string(home.join(".claude.json")).unwrap()).unwrap();
    assert!(claude_after_equip["mcpServers"].get("custom_analytics").is_some());

    // 5. Stash skill -> materialized into ~/.agents/skills/ops-runbook/SKILL.md and disabled
    let (code, sk_stash) = http_req(
        addr,
        "POST",
        "/api/market/install",
        r#"{"item_id":"ops-runbook","mode":"stash"}"#,
    )
    .await;
    assert_eq!(code, 200, "stash ops-runbook failed: {}", sk_stash);
    assert_eq!(sk_stash["install"]["ownership"], "in_warehouse");
    assert!(home.join(".agents/skills/ops-runbook/SKILL.md").is_file());
    assert_eq!(sk_stash["market"]["warehouse"]["stashed_skills"], 1);

    // 6. Equip skill -> transitions to equipped & active in LoadoutView
    let (code, sk_equip) = http_req(
        addr,
        "POST",
        "/api/market/install",
        r#"{"item_id":"ops-runbook","mode":"equip"}"#,
    )
    .await;
    assert_eq!(code, 200, "equip ops-runbook failed: {}", sk_equip);
    assert_eq!(sk_equip["install"]["ownership"], "equipped");
    let chip = sk_equip["loadout"]["slots"]["chips"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "ops-runbook")
        .unwrap();
    assert_eq!(chip["equipped"], true);

    // 7. Delete market source -> removed cleanly
    let (code, del_res) = http_req(addr, "DELETE", "/api/market/sources/team-warehouse", "").await;
    assert_eq!(code, 200, "delete source failed: {}", del_res);
    assert!(!del_res["sources"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["id"] == "team-warehouse"));
    let (code, _) = http_req(addr, "DELETE", "/api/market/sources/does_not_exist", "").await;
    assert_eq!(code, 404);

    state.guard.stop();
    srv.abort();
}

#[tokio::test]
async fn iter13_blueprints_deep_research_and_lean_daily_with_protected_plinth() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();

    let mut m = EnvManifest::default();
    m.mcp_servers
        .insert("plinth".into(), base_mcp_spec("/usr/bin/echo", vec!["mcp-serve"]));
    m.mcp_servers
        .insert("codegraph".into(), base_mcp_spec("/usr/bin/echo", vec!["cg"]));

    let (addr, state, srv) = spawn_test_server(home, m).await;

    // 1. Apply `deep_research` blueprint
    let (code, deep_res) = http_req(
        addr,
        "POST",
        "/api/market/blueprint",
        r#"{"blueprint_id":"deep_research"}"#,
    )
    .await;
    assert_eq!(code, 200, "apply deep_research failed: {}", deep_res);
    assert_eq!(deep_res["blueprint"]["blueprint_id"], "deep_research");
    assert!(deep_res["blueprint"]["snapshot_id"].as_str().is_some());

    let equipped: Vec<&str> = deep_res["blueprint"]["equipped_mcps"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    for expected in ["deepwiki", "context7", "searchcode", "fetch", "plinth"] {
        assert!(
            equipped.contains(&expected),
            "expected `{}` equipped in deep_research: {:?}",
            expected,
            equipped
        );
    }
    assert!(
        !equipped.contains(&"codegraph"),
        "non-blueprint `codegraph` must be stashed: {:?}",
        equipped
    );

    // Check materialized skills & active_match_pct
    assert!(home.join(".agents/skills/brainstorming/SKILL.md").is_file());
    assert!(home.join(".agents/skills/code-review/SKILL.md").is_file());
    let deep_bp = deep_res["market"]["blueprints"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["id"] == "deep_research")
        .unwrap();
    assert_eq!(deep_bp["active_match_pct"], 100);

    let deep_tokens = deep_res["loadout"]["weight"]["used_tokens"].as_u64().unwrap();
    let claude_deep: Value =
        serde_json::from_str(&fs::read_to_string(home.join(".claude.json")).unwrap()).unwrap();
    assert!(claude_deep["mcpServers"].get("deepwiki").is_some());
    assert!(claude_deep["mcpServers"].get("codegraph").is_none());
    assert!(claude_deep["mcpServers"].get("plinth").is_some());

    // 2. Apply `lean_daily` blueprint -> stashes deepwiki/searchcode/fetch, keeps plinth + context7, drops token weight
    let (code, lean_res) = http_req(
        addr,
        "POST",
        "/api/market/blueprint",
        r#"{"blueprint_id":"lean_daily"}"#,
    )
    .await;
    assert_eq!(code, 200, "apply lean_daily failed: {}", lean_res);

    let lean_equipped: Vec<&str> = lean_res["blueprint"]["equipped_mcps"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(lean_equipped.contains(&"plinth"));
    assert!(lean_equipped.contains(&"context7"));
    for stashed in ["deepwiki", "searchcode", "fetch"] {
        assert!(
            !lean_equipped.contains(&stashed),
            "expected `{}` stashed under lean_daily: {:?}",
            stashed,
            lean_equipped
        );
    }
    assert!(home
        .join(".agents/skills/verification-before-completion/SKILL.md")
        .is_file());

    let lean_tokens = lean_res["loadout"]["weight"]["used_tokens"].as_u64().unwrap();
    assert!(
        lean_tokens < deep_tokens,
        "expected token weight drop under lean_daily ({} < {})",
        lean_tokens,
        deep_tokens
    );

    let claude_lean: Value =
        serde_json::from_str(&fs::read_to_string(home.join(".claude.json")).unwrap()).unwrap();
    assert!(claude_lean["mcpServers"].get("plinth").is_some());
    assert!(claude_lean["mcpServers"].get("context7").is_some());
    assert!(claude_lean["mcpServers"].get("deepwiki").is_none());

    // Rollback restores pre-lean_daily ~/.claude.json with deepwiki
    let (code, rb) = http_req(addr, "POST", "/api/rollback", r#"{"dry_run":false}"#).await;
    assert_eq!(code, 200, "rollback failed: {}", rb);
    let claude_rb: Value =
        serde_json::from_str(&fs::read_to_string(home.join(".claude.json")).unwrap()).unwrap();
    assert!(claude_rb["mcpServers"].get("deepwiki").is_some());

    state.guard.stop();
    srv.abort();
}

#[tokio::test]
async fn iter13_http_json_and_git_repo_sources_fetch_and_cache() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();

    // 1. Ephemeral HTTP JSON registry server on 127.0.0.1
    let registry_app = Router::new().route(
        "/registry.json",
        get(|| async {
            Json(json!({
                "items": [
                    {
                        "id": "acme_http_tool",
                        "name": "Acme HTTP Tool",
                        "kind": "mcp",
                        "domain": "security",
                        "summary": "Ephemeral HTTP JSON registry weapon",
                        "transport": "http",
                        "url": "https://acme.example.com/mcp",
                        "est_tokens": 220,
                        "est_tools": 3,
                        "tags": ["acme", "http"]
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

    // 2. Local Git repository warehouse
    let git_origin = home.join("origin-repo");
    fs::create_dir_all(git_origin.join("git-review-chip")).unwrap();
    fs::write(
        git_origin.join("git-review-chip/SKILL.md"),
        "---\nname: git-review-chip\ndescription: Inspect git repository branches and staged commits safely.\n---\n# git-review-chip\n",
    )
    .unwrap();
    let status = Command::new("git")
        .args(["init"])
        .current_dir(&git_origin)
        .output()
        .unwrap();
    assert!(status.status.success());
    let _ = Command::new("git")
        .args(["add", "."])
        .current_dir(&git_origin)
        .output()
        .unwrap();
    let commit = Command::new("git")
        .args([
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-m",
            "init warehouse",
        ])
        .current_dir(&git_origin)
        .output()
        .unwrap();
    assert!(commit.status.success(), "git commit failed");

    let mut m = EnvManifest::default();
    m.mcp_servers
        .insert("plinth".into(), base_mcp_spec("/usr/bin/echo", vec!["mcp-serve"]));
    let (addr, state, srv) = spawn_test_server(home, m).await;

    // Connect HttpJson source
    let reg_url = format!("http://{}/registry.json", reg_addr);
    let (code, conn_http) = http_req(
        addr,
        "POST",
        "/api/market/sources",
        &serde_json::to_string(&json!({
            "id": "acme-http",
            "name": "Acme Registry",
            "kind": "http_json",
            "url": reg_url,
            "enabled": true
        }))
        .unwrap(),
    )
    .await;
    assert_eq!(code, 200, "connect http_json failed: {}", conn_http);
    let http_src = conn_http["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "acme-http")
        .unwrap();
    assert_eq!(http_src["status"], "online");
    assert_eq!(http_src["item_count"], 1);
    assert!(conn_http["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|i| i["id"] == "acme_http_tool"));
    assert!(home.join(".plinth/cache/markets/acme-http.json").is_file());

    // Shut down HTTP registry server, verify cache persistence works both normally and on offline ?refresh=true
    reg_srv.abort();
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    let (code, cached_view) = http_req(addr, "GET", "/api/market", "").await;
    assert_eq!(code, 200);
    let cached_src = cached_view["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "acme-http")
        .unwrap();
    assert_eq!(cached_src["status"], "cached");
    assert!(cached_view["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|i| i["id"] == "acme_http_tool"));

    let (code, fallback_view) = http_req(addr, "GET", "/api/market?refresh=true", "").await;
    assert_eq!(code, 200);
    let fb_src = fallback_view["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "acme-http")
        .unwrap();
    assert_eq!(fb_src["status"], "cached");
    assert!(fb_src["last_error"].as_str().is_some());
    assert!(fallback_view["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|i| i["id"] == "acme_http_tool"));

    // Connect GitRepo source via file:// URL
    let git_url = format!("file://{}", git_origin.display());
    let (code, conn_git) = http_req(
        addr,
        "POST",
        "/api/market/sources",
        &serde_json::to_string(&json!({
            "id": "git-warehouse",
            "name": "Git Warehouse",
            "kind": "git_repo",
            "url": git_url,
            "enabled": true
        }))
        .unwrap(),
    )
    .await;
    assert_eq!(code, 200, "connect git_repo failed: {}", conn_git);
    let git_src = conn_git["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "git-warehouse")
        .unwrap();
    assert_eq!(git_src["status"], "online");
    assert!(conn_git["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|i| i["id"] == "git-review-chip" && i["kind"] == "skill"));

    state.guard.stop();
    srv.abort();
}

#[test]
fn iter13_mcp_serve_market_search_install_and_propose_only() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    let data_dir = home.join(".plinth");
    let manifest_path = data_dir.join("env.toml");

    let mut m = EnvManifest::default();
    m.mcp_servers
        .insert("plinth".into(), base_mcp_spec("/usr/bin/echo", vec!["mcp-serve"]));
    m.save(&manifest_path).unwrap();

    fs::write(
        home.join(".claude.json"),
        r#"{"numStartups": 7, "mcpServers": {}}"#,
    )
    .unwrap();

    let mut client = McpClient::spawn(home);
    let _ = client.call("initialize", json!({ "protocolVersion": "2024-11-05" }));

    let tools_resp = client.call("tools/list", json!({}));
    let tools = tools_resp["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 20);
    assert!(tools.iter().any(|t| t["name"] == "plinth_market_search"));
    assert!(tools.iter().any(|t| t["name"] == "plinth_market_install"));

    // 1. Search catalog via plinth_market_search
    let (is_err, search_res) = client.call_tool(
        "plinth_market_search",
        json!({ "domain": "research", "query": "deepwiki" }),
    );
    assert!(!is_err, "market_search failed: {}", search_res);
    let found = search_res["items"].as_array().unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0]["id"], "deepwiki");

    // 1b. Default persist=false mounts market MCP as Session Lease without editing env.toml
    let before_lease_toml = fs::read_to_string(&manifest_path).unwrap();
    let (is_err, lease_res) = client.call_tool(
        "plinth_market_install",
        json!({
            "item_id": "fetch",
            "mode": "equip",
            "reason": "ephemeral web fetch lease"
        }),
    );
    assert!(!is_err, "market_install session lease failed: {}", lease_res);
    assert_eq!(lease_res["scope"], "session_lease");
    assert_eq!(lease_res["persisted"], false);
    assert_eq!(fs::read_to_string(&manifest_path).unwrap(), before_lease_toml);

    // 2. Equip item permanently via plinth_market_install with persist=true
    let (is_err, install_res) = client.call_tool(
        "plinth_market_install",
        json!({
            "item_id": "deepwiki",
            "mode": "equip",
            "persist": true,
            "reason": "need repository wiki docs"
        }),
    );
    assert!(!is_err, "market_install equip failed: {}", install_res);
    assert_eq!(install_res["applied"], true);
    assert!(install_res["install"]["snapshot_id"].as_str().is_some());

    let claude_json: Value =
        serde_json::from_str(&fs::read_to_string(home.join(".claude.json")).unwrap()).unwrap();
    assert_eq!(claude_json["numStartups"], 7);
    assert!(claude_json["mcpServers"].get("deepwiki").is_some());

    // Verify audit event logged as `agent_market_install`
    let engine = ProjectionEngine::new(home.to_path_buf(), &data_dir).unwrap();
    let events = engine.db.list_audit_events(20).unwrap();
    assert!(
        events.iter().any(|e| e.event_type == "agent_market_install"),
        "expected agent_market_install audit event: {:?}",
        events
    );

    // 3. Protected MCP cannot be stashed by agent
    let (is_err, prot_err) = client.call_tool(
        "plinth_market_install",
        json!({ "item_id": "plinth", "mode": "stash" }),
    );
    assert!(is_err, "protected MCP stash should be blocked");
    assert!(prot_err["error"]
        .as_str()
        .unwrap()
        .contains("protected_mcps"));

    // 4. Apply blueprint via plinth_market_install
    let (is_err, bp_res) = client.call_tool(
        "plinth_market_install",
        json!({ "blueprint_id": "lean_daily", "persist": true, "reason": "minimize context tokens" }),
    );
    assert!(!is_err, "blueprint install failed: {}", bp_res);
    assert_eq!(bp_res["applied"], true);
    let claude_lean: Value =
        serde_json::from_str(&fs::read_to_string(home.join(".claude.json")).unwrap()).unwrap();
    assert!(claude_lean["mcpServers"].get("context7").is_some());
    assert!(claude_lean["mcpServers"].get("plinth").is_some());
    assert!(claude_lean["mcpServers"].get("deepwiki").is_none());

    drop(client);

    // 5. propose_only mode never mutates env.toml on disk
    let mut m2 = EnvManifest::load(&manifest_path).unwrap();
    m2.agent_api.mode = AgentApiMode::ProposeOnly;
    m2.save(&manifest_path).unwrap();
    let before = fs::read_to_string(&manifest_path).unwrap();

    let mut prop_client = McpClient::spawn(home);
    let _ = prop_client.call("initialize", json!({}));
    let (is_err, prop_res) = prop_client.call_tool(
        "plinth_market_install",
        json!({ "item_id": "figma", "mode": "equip" }),
    );
    assert!(!is_err, "propose_only market_install failed: {}", prop_res);
    assert_eq!(prop_res["mode"], "propose_only");
    assert_eq!(prop_res["applied"], false);
    assert!(prop_res["plan"]["changes_needed"].as_u64().unwrap() >= 1);
    assert_eq!(fs::read_to_string(&manifest_path).unwrap(), before);
}
