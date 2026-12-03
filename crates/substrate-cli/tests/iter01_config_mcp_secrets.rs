use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use substrate_adapters::{import_local_manifest, run_audit, ProjectionEngine};
use substrate_core::{detect_plaintext_secret, EnvManifest, HookSpec, McpServerSpec, McpTransport};
use tempfile::TempDir;

fn base_mcp() -> McpServerSpec {
    McpServerSpec {
        enabled: true,
        transport: None,
        command: Some("/usr/bin/echo".into()),
        args: vec!["ok".into()],
        cwd: None,
        url: None,
        headers: BTreeMap::new(),
        timeout_secs: None,
        env: BTreeMap::new(),
        env_vars: vec![],
        enabled_tools: vec![],
        disabled_tools: vec![],
        harnesses: vec!["claude".into(), "codex".into(), "antigravity".into(), "omp".into()],
    }
}

#[test]
fn iter01_shadow_config_unpinned_runner_secrets_and_foreign_var_audit() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    fs::create_dir_all(home.join(".claude")).unwrap();
    // I1-01: Silently ignored ~/.claude/mcp.json
    fs::write(home.join(".claude/mcp.json"), r#"{"mcpServers":{}}"#).unwrap();

    // I1-17: Backup clutter (>10 .bak files)
    for i in 0..11 {
        fs::write(home.join(format!(".claude/settings.json.bak.{}", i)), "{}").unwrap();
    }

    let mut m = EnvManifest::default();
    // I1-02 + I1-04 + I1-05
    let mut bad = base_mcp();
    bad.command = Some("npx".into());
    bad.args = vec!["-y".into(), "@modelcontextprotocol/server-github".into(), "${CLAUDE_PLUGIN_ROOT}/run".into()];
    bad.env.insert("GITHUB_TOKEN".into(), "ghp_1234567890abcdef1234567890".into());
    m.mcp_servers.insert("risky".into(), bad);

    let audit = run_audit(home, &m);
    let cats: Vec<&str> = audit.findings.iter().map(|f| f.category.as_str()).collect();
    assert!(cats.contains(&"shadow_config"), "missing shadow_config: {:?}", cats);
    assert!(cats.contains(&"unpinned_runner"), "missing unpinned_runner: {:?}", cats);
    assert!(cats.contains(&"plaintext_secret"), "missing plaintext_secret: {:?}", cats);
    assert!(cats.contains(&"foreign_var_leak"), "missing foreign_var_leak: {:?}", cats);
    assert!(cats.contains(&"backup_clutter"), "missing backup_clutter: {:?}", cats);
    assert!(detect_plaintext_secret("sk-abc123456789").is_some());
    assert!(detect_plaintext_secret("${env:OPENAI_API_KEY}").is_none());
}

#[test]
fn iter01_headers_transport_enabled_timeout_cwd_and_codex_env_vars_promotion() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().to_path_buf();
    let data = home.join(".substrate");
    std::env::set_var("SUBSTRATE_TEST_API_KEY", "resolved_secret_val");

    let mut m = EnvManifest::default();
    // Disabled server (I1-08) must NOT be projected
    let mut off = base_mcp();
    off.enabled = false;
    m.mcp_servers.insert("disabled_srv".into(), off);

    // Remote SSE server with headers + timeout + env interpolation (I1-03, I1-06, I1-07, I1-09)
    let mut remote = base_mcp();
    remote.command = None;
    remote.args.clear();
    remote.url = Some("https://mcp.example.com/sse".into());
    remote.transport = Some(McpTransport::Sse);
    remote.timeout_secs = Some(30);
    remote.headers.insert("Authorization".into(), "Bearer ${env:SUBSTRATE_TEST_API_KEY}".into());
    m.mcp_servers.insert("remote_sse".into(), remote);

    // Stdio server with cwd + ${env:VAR} -> Codex promotes to env_vars (I1-10, I1-11)
    let mut local = base_mcp();
    local.cwd = Some("/tmp".into());
    local.env.insert("SUBSTRATE_TEST_API_KEY".into(), "${env:SUBSTRATE_TEST_API_KEY}".into());
    m.mcp_servers.insert("local_stdio".into(), local);

    let engine = ProjectionEngine::new(home.clone(), &data).unwrap();
    // I1-18: Plan includes diff_preview for Class B targets
    let plan = engine.plan(&m).unwrap();
    let claude_item = plan.items.iter().find(|i| i.harness == "claude").unwrap();
    assert!(claude_item.diff_preview.as_deref().unwrap_or("").contains("remote_sse"));

    engine.apply(&m, "iter01").unwrap();

    // Check Claude JSON projection & 0600 permissions (I1-19)
    let cj_path = home.join(".claude.json");
    let cj = fs::read_to_string(&cj_path).unwrap();
    assert!(!cj.contains("disabled_srv"));
    assert!(cj.contains("\"type\": \"sse\""));
    assert!(cj.contains("\"Authorization\": \"Bearer resolved_secret_val\""));
    assert!(cj.contains("\"cwd\": \"/tmp\""));
    assert!(cj.contains("\"timeout\": 30"));
    let mode = fs::metadata(&cj_path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "secret-bearing Class B file must be 0600");

    // Check Codex TOML projection: http_headers, startup_timeout_sec, and env_vars auto-promotion!
    let ct = fs::read_to_string(home.join(".codex/config.toml")).unwrap();
    assert!(ct.contains("http_headers"));
    assert!(ct.contains("startup_timeout_sec = 30"));
    assert!(ct.contains("env_vars = [\"SUBSTRATE_TEST_API_KEY\"]"));
    assert!(!ct.contains("disabled_srv"));
}

#[test]
fn iter01_validation_rejects_bad_manifest_and_corrupted_class_b_is_protected() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().to_path_buf();
    let data = home.join(".substrate");
    let engine = ProjectionEngine::new(home.clone(), &data).unwrap();

    // I1-12: Invalid manifest (both command and url, plus invalid hook JSON)
    let mut bad_m = EnvManifest::default();
    let mut both = base_mcp();
    both.url = Some("https://example.com".into());
    bad_m.mcp_servers.insert("ambiguous".into(), both);
    bad_m.hooks.insert("bad_hook".into(), HookSpec {
        harness: "claude".into(),
        target_rel: ".claude/settings.json".into(),
        raw_json: "{ not valid json".into(),
    });
    let val = bad_m.validate();
    assert!(!val.valid);
    assert_eq!(val.errors, 2);
    assert!(engine.apply(&bad_m, "should_fail").is_err());

    // I1-14: Corrupted ~/.claude.json must NOT be destructively overwritten!
    fs::write(home.join(".claude.json"), "{ corrupted json !!!").unwrap();
    let mut good_m = EnvManifest::default();
    good_m.mcp_servers.insert("ok".into(), base_mcp());
    assert!(engine.apply(&good_m, "protect_corrupt").is_err());
    assert_eq!(fs::read_to_string(home.join(".claude.json")).unwrap(), "{ corrupted json !!!");
}

#[test]
fn iter01_multi_harness_import_dedup_and_secret_sanitization() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    fs::create_dir_all(home.join(".gemini/config")).unwrap();
    fs::create_dir_all(home.join(".omp/agent")).unwrap();

    // Same server `shared_srv` in Claude + Antigravity + omp, with a plaintext secret in env!
    fs::write(
        home.join(".claude.json"),
        r#"{"mcpServers":{"shared_srv":{"command":"echo","args":["1"],"env":{"OPENAI_KEY":"sk-live1234567890"}}}}"#,
    )
    .unwrap();
    fs::write(
        home.join(".gemini/config/mcp_config.json"),
        r#"{"mcpServers":{"shared_srv":{"command":"echo","args":["1"]}}}"#,
    )
    .unwrap();
    fs::write(
        home.join(".omp/agent/mcp.json"),
        r#"{"mcpServers":{"shared_srv":{"command":"echo","args":["1"]}}}"#,
    )
    .unwrap();

    // I1-15 + I1-16
    let imported = import_local_manifest(home);
    let srv = imported.mcp_servers.get("shared_srv").unwrap();
    assert_eq!(srv.harnesses, vec!["claude", "antigravity", "omp"]);
    assert_eq!(srv.env.get("OPENAI_KEY").map(|s| s.as_str()), Some("${env:OPENAI_KEY}"));
}
