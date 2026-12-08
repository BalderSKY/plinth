use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use plinth_core::{AgentApiMode, EnvManifest, ProfileSpec};
use tempfile::TempDir;

fn bin_path() -> &'static str {
    env!("CARGO_BIN_EXE_plinth")
}

struct McpClient {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    stdout: BufReader<std::process::ChildStdout>,
    next_id: u64,
}

impl McpClient {
    fn spawn(home: &std::path::Path) -> Self {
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
        assert!(!line.trim().is_empty(), "empty response for {}", method);
        let resp: Value = serde_json::from_str(line.trim())
            .unwrap_or_else(|e| panic!("invalid JSON on stdout `{}`: {}", line.trim(), e));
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

#[test]
fn iter11_mcp_serve_handshake_equip_profile_skill_rollback_and_safety() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    let data_dir = home.join(".plinth");
    let manifest_path = data_dir.join("env.toml");

    // Seed initial manifest with default + lean profiles and a protected `plinth` MCP
    let mut m = EnvManifest::default();
    m.profiles.insert(
        "lean".into(),
        ProfileSpec {
            description: Some("Minimal loadout".into()),
            inherit_global_mcp: false,
            mcp_servers: Some(vec!["plinth".into()]),
            ..Default::default()
        },
    );
    m.save(&manifest_path).unwrap();

    // Pre-create a ~/.claude.json with existing runtime keys to ensure surgical preservation
    std::fs::write(
        home.join(".claude.json"),
        r#"{"numStartups": 42, "mcpServers": {}}"#,
    )
    .unwrap();

    let mut client = McpClient::spawn(home);

    // 1. Handshake + notifications/initialized (must not emit a response) + tools/list
    let init_resp = client.call(
        "initialize",
        json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": { "name": "test-agent", "version": "1.0" }
        }),
    );
    assert_eq!(init_resp["result"]["serverInfo"]["name"], "plinth");
    // KV-Cache prefix_stable_mode defaults to true, so tools.listChanged is false by default.
    assert_eq!(init_resp["result"]["capabilities"]["tools"]["listChanged"], false);
    client.notify("notifications/initialized", json!({}));

    let tools_resp = client.call("tools/list", json!({}));
    let tools = tools_resp["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 20, "expected 20 equipment bay + gateway + workspace + skill autonomy tools");

    // 1b. Default persist=false mounts an ephemeral Session Lease without modifying env.toml
    let toml_before_lease = std::fs::read_to_string(&manifest_path).unwrap();
    let (is_err, lease_payload) = client.call_tool(
        "plinth_equip_mcp",
        json!({
            "name": "ephemeral_docs",
            "action": "upsert",
            "transport": "http",
            "url": "https://mcp.context7.com/mcp",
            "ttl_secs": 300,
            "reason": "session lease check"
        }),
    );
    assert!(!is_err, "session lease equip failed: {}", lease_payload);
    assert_eq!(lease_payload["scope"], "session_lease");
    assert_eq!(lease_payload["persisted"], false);
    assert_eq!(lease_payload["expires_in_secs"], 300);
    assert_eq!(
        std::fs::read_to_string(&manifest_path).unwrap(),
        toml_before_lease,
        "default session lease must not modify env.toml"
    );

    // 2. Equip a new HTTP MCP server (`context7`) permanently via persist=true
    let (is_err, payload) = client.call_tool(
        "plinth_equip_mcp",
        json!({
            "name": "context7",
            "action": "upsert",
            "transport": "http",
            "url": "https://mcp.context7.com/mcp",
            "harnesses": ["claude", "codex"],
            "persist": true,
            "reason": "need live library docs"
        }),
    );
    assert!(!is_err, "equip context7 failed: {}", payload);
    assert_eq!(payload["persisted"], true);
    assert_eq!(payload["applied"], true);
    assert!(payload["report"]["snapshot_id"].as_str().is_some());

    // Verify ~/.claude.json surgically got `context7` AND preserved `numStartups: 42`
    let claude_json: Value =
        serde_json::from_str(&std::fs::read_to_string(home.join(".claude.json")).unwrap()).unwrap();
    assert_eq!(claude_json["numStartups"], 42);
    assert_eq!(
        claude_json["mcpServers"]["context7"]["url"],
        "https://mcp.context7.com/mcp"
    );

    // 3. Reject plaintext secret injection even via Agent MCP API
    let (is_err, err_payload) = client.call_tool(
        "plinth_equip_mcp",
        json!({
            "name": "leaky",
            "action": "upsert",
            "transport": "stdio",
            "command": "echo",
            "env": { "API_KEY": "sk-supersecret1234567890abcdef" }
        }),
    );
    assert!(is_err, "plaintext secret should be rejected");
    assert!(err_payload["error"]
        .as_str()
        .unwrap()
        .contains("validation failed"));

    // 4. Protect `plinth` self-entry from disable/remove
    let (is_err, _) = client.call_tool(
        "plinth_equip_mcp",
        json!({
            "name": "plinth",
            "action": "upsert",
            "transport": "stdio",
            "command": "plinth",
            "args": ["mcp-serve"],
            "persist": true
        }),
    );
    assert!(!is_err);
    let (is_err, prot_err) = client.call_tool(
        "plinth_equip_mcp",
        json!({
            "name": "plinth",
            "action": "disable"
        }),
    );
    assert!(is_err, "protected MCP must not be disabled by agent");
    assert!(prot_err["error"]
        .as_str()
        .unwrap()
        .contains("protected_mcps"));

    // 5. Switch profile to `lean` -> `context7` should be removed from ~/.claude.json
    let (is_err, prof_res) = client.call_tool(
        "plinth_switch_profile",
        json!({
            "profile": "lean",
            "reason": "save context window"
        }),
    );
    assert!(!is_err, "profile switch failed: {}", prof_res);
    let claude_lean: Value =
        serde_json::from_str(&std::fs::read_to_string(home.join(".claude.json")).unwrap()).unwrap();
    assert!(claude_lean["mcpServers"].get("context7").is_none());
    assert!(claude_lean["mcpServers"].get("plinth").is_some());

    // 6. Toggle skill off and back on
    let (is_err, sk_off) = client.call_tool(
        "plinth_toggle_skill",
        json!({ "skill": "r3f-*", "enabled": false }),
    );
    assert!(!is_err, "skill off failed: {}", sk_off);
    assert!(sk_off["skills_config"]["disabled"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "r3f-*"));

    let (is_err, sk_on) = client.call_tool(
        "plinth_toggle_skill",
        json!({ "skill": "r3f-*", "enabled": true }),
    );
    assert!(!is_err, "skill on failed: {}", sk_on);
    let disabled_after_on = sk_on["skills_config"]
        .get("disabled")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    assert!(!disabled_after_on.iter().any(|v| v == "r3f-*"));

    // 7. Rollback restores latest pre-apply snapshot cleanly
    let (is_err, rb) = client.call_tool("plinth_rollback", json!({ "dry_run": false }));
    assert!(!is_err, "rollback failed: {}", rb);
    assert!(rb["snapshot_id"].as_str().is_some());
}

#[test]
fn iter11_mcp_serve_propose_only_mode_never_writes_disk() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    let manifest_path = home.join(".plinth").join("env.toml");

    let mut m = EnvManifest::default();
    m.agent_api.mode = AgentApiMode::ProposeOnly;
    m.save(&manifest_path).unwrap();

    let before = std::fs::read_to_string(&manifest_path).unwrap();
    let mut client = McpClient::spawn(home);
    let _ = client.call("initialize", json!({}));

    let (is_err, res) = client.call_tool(
        "plinth_equip_mcp",
        json!({
            "name": "deepwiki",
            "action": "upsert",
            "transport": "http",
            "url": "https://mcp.deepwiki.com/mcp"
        }),
    );
    assert!(!is_err, "propose_only should succeed with dry-run plan: {}", res);
    assert_eq!(res["mode"], "propose_only");
    assert_eq!(res["applied"], false);
    assert!(res["plan"]["changes_needed"].as_u64().unwrap() >= 1);

    // Manifest on disk must remain byte-identical!
    let after = std::fs::read_to_string(&manifest_path).unwrap();
    assert_eq!(before, after);
}
