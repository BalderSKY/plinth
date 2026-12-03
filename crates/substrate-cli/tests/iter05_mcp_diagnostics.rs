use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use substrate_adapters::{check_mcp_health, HealthStatus};
use substrate_core::{EnvManifest, McpServerSpec};
use tempfile::TempDir;

fn base_spec() -> McpServerSpec {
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
        harnesses: vec!["claude".into()],
    }
}

#[test]
fn iter05_live_stdio_probe_clean_polluted_and_timeout_zero_zombie() {
    let tmp = TempDir::new().unwrap();

    // 1. Clean mock MCP stdio server (returns valid JSON-RPC 2.0 initialize result)
    let clean_sh = tmp.path().join("clean_mcp.sh");
    fs::write(
        &clean_sh,
        "#!/bin/bash\nread -r line\necho '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocolVersion\":\"2024-11-05\",\"serverInfo\":{\"name\":\"mock-mcp\",\"version\":\"1.2.3\"}}}'\n",
    )
    .unwrap();
    fs::set_permissions(&clean_sh, fs::Permissions::from_mode(0o755)).unwrap();

    // 2. Stdout-polluted mock MCP server (prints banner before JSON-RPC!)
    let polluted_sh = tmp.path().join("polluted_mcp.sh");
    fs::write(
        &polluted_sh,
        "#!/bin/bash\nread -r line\necho 'DEBUG: loading dotenv...'\necho '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"serverInfo\":{\"name\":\"dirty\"}}}'\n",
    )
    .unwrap();
    fs::set_permissions(&polluted_sh, fs::Permissions::from_mode(0o755)).unwrap();

    // 3. Hanging server (tests bounded timeout + zero zombie kill)
    let hang_sh = tmp.path().join("hang_mcp.sh");
    fs::write(&hang_sh, "#!/bin/bash\necho 'starting slow' >&2\nsleep 30\n").unwrap();
    fs::set_permissions(&hang_sh, fs::Permissions::from_mode(0o755)).unwrap();

    let mut m = EnvManifest::default();

    let mut s1 = base_spec();
    s1.command = Some(clean_sh.to_string_lossy().to_string());
    m.mcp_servers.insert("clean".into(), s1);

    let mut s2 = base_spec();
    s2.command = Some(polluted_sh.to_string_lossy().to_string());
    m.mcp_servers.insert("polluted".into(), s2);

    let mut s3 = base_spec();
    s3.command = Some(hang_sh.to_string_lossy().to_string());
    m.mcp_servers.insert("hanging".into(), s3);

    let rep = check_mcp_health(&m, true, 300);
    assert_eq!(rep.total, 3);

    let c = rep.servers.iter().find(|s| s.name == "clean").unwrap();
    assert_eq!(c.status, HealthStatus::Healthy);
    assert_eq!(c.server_info.as_deref(), Some("mock-mcp@1.2.3"));
    assert!(!c.stdout_polluted);
    assert!(c.latency_ms.is_some());

    let p = rep.servers.iter().find(|s| s.name == "polluted").unwrap();
    assert!(p.stdout_polluted);
    assert_eq!(p.status, HealthStatus::Unhealthy);

    let h = rep.servers.iter().find(|s| s.name == "hanging").unwrap();
    assert_eq!(h.status, HealthStatus::Unhealthy);
    assert!(h.issues.iter().any(|i| i.contains("timed out")));
}

#[test]
fn iter05_static_binary_cwd_missing_env_url_and_disabled_checks() {
    let mut m = EnvManifest::default();

    // Missing binary ENOENT + bad cwd + missing env var
    let mut bad = base_spec();
    bad.command = Some("/nonexistent/mcp-bin-xyz".into());
    bad.cwd = Some("/nonexistent/dir-xyz".into());
    bad.env.insert("API_KEY".into(), "${env:SUBSTRATE_DEFINITELY_UNSET_VAR_999}".into());
    m.mcp_servers.insert("broken".into(), bad);

    // Invalid URL scheme
    let mut bad_url = base_spec();
    bad_url.url = Some("ftp://bad-scheme.example/mcp".into());
    m.mcp_servers.insert("bad_url".into(), bad_url);

    // Disabled server
    let mut off = base_spec();
    off.enabled = false;
    off.command = Some("npx".into());
    m.mcp_servers.insert("off".into(), off);

    let rep = check_mcp_health(&m, false, 500);
    assert_eq!(rep.disabled, 1);
    assert_eq!(rep.unhealthy, 2);

    let b = rep.servers.iter().find(|s| s.name == "broken").unwrap();
    assert!(b.missing_env_vars.contains(&"SUBSTRATE_DEFINITELY_UNSET_VAR_999".to_string()));
    assert!(b.issues.iter().any(|i| i.contains("ENOENT")));
    assert!(b.issues.iter().any(|i| i.contains("cwd")));
}
