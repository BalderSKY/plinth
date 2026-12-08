use std::process::Command;
use plinth_adapters::{HarnessAdapter, HarnessMetadata, HarnessRegistry, HarnessTier};
use plinth_core::{AgentApiMode, EnvManifest};

struct CustomHarness;
impl HarnessAdapter for CustomHarness {
    fn metadata(&self) -> HarnessMetadata {
        HarnessMetadata {
            id: "cursor".into(),
            display_name: "Cursor".into(),
            tier: HarnessTier::Community,
            supports_mcp: true,
            supports_rules: true,
            supports_hooks: false,
            mcp_config_rel: Some(".cursor/mcp.json".into()),
            rules_config_rel: Some(".cursor/rules.md".into()),
        }
    }
}

#[test]
fn iter17_v1_schema_lenient_parse_migrate_cli_and_harness_registry() {
    let legacy_toml = r#"
version = 1
active_profile = "default"
max_startup_tokens = 9000
max_mcp_tools_warn = 75

[agent_api]
enabled = true
mode = "propose_only"
protected_mcps = ["plinth", "vault"]

[gateway]
enabled = true
hotbar = ["codegraph"]
default_lease_ttl_secs = 900
"#;

    let legacy_keys = EnvManifest::detect_legacy_keys(legacy_toml);
    assert_eq!(legacy_keys.len(), 4);

    let parsed = EnvManifest::parse_str(legacy_toml).unwrap();
    assert_eq!(parsed.max_startup_tokens, 9000);
    assert_eq!(parsed.max_mcp_tools_warn, 75);
    assert_eq!(parsed.agent_api.mode, AgentApiMode::ProposeOnly);
    assert!(parsed.gateway.enabled);
    assert_eq!(parsed.gateway.hotbar, vec!["codegraph"]);

    let canonical_v1 = parsed.to_v1_toml_string().unwrap();
    assert!(canonical_v1.contains("[budget]"));
    assert!(canonical_v1.contains("[agent]"));
    assert!(EnvManifest::detect_legacy_keys(&canonical_v1).is_empty());

    let reparsed = EnvManifest::parse_str(&canonical_v1).unwrap();
    assert_eq!(reparsed.max_startup_tokens, 9000);
    assert_eq!(reparsed.max_mcp_tools_warn, 75);
    assert_eq!(reparsed.agent_api.mode, AgentApiMode::ProposeOnly);
    assert!(reparsed.gateway.enabled);
    assert_eq!(reparsed.gateway.hotbar, vec!["codegraph"]);
    assert_eq!(reparsed.gateway.default_lease_ttl_secs, 900);

    // Verify `plinth migrate` CLI end-to-end
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join(".plinth");
    std::fs::create_dir_all(&data).unwrap();
    let env_path = data.join("env.toml");
    std::fs::write(&env_path, legacy_toml).unwrap();

    let bin = env!("CARGO_BIN_EXE_plinth");
    let out = Command::new(bin)
        .args([
            "--home",
            tmp.path().to_str().unwrap(),
            "--data-dir",
            data.to_str().unwrap(),
            "migrate",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "plinth migrate failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(data.join("env.toml.pre-v1.bak").exists());
    let after = std::fs::read_to_string(&env_path).unwrap();
    assert!(after.contains("[budget]"));
    assert!(after.contains("[agent]"));
    assert!(EnvManifest::detect_legacy_keys(&after).is_empty());

    // Verify HarnessRegistry official Tier-1 + Community Tier-2 + extensible registration
    let mut registry = HarnessRegistry::v1_default();
    assert_eq!(registry.official_ids(), vec!["claude", "codex"]);
    assert_eq!(
        registry.get("claude").unwrap().tier(),
        HarnessTier::Official
    );
    assert_eq!(
        registry.get("antigravity").unwrap().tier(),
        HarnessTier::Community
    );
    registry.register(Box::new(CustomHarness));
    assert!(registry.get("cursor").is_some());
    assert!(registry.default_mcp_harnesses().contains(&"cursor".to_string()));
}
