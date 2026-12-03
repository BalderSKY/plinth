use std::collections::BTreeMap;
use std::fs;
use substrate_adapters::{
    export_portable_bundle, generate_lockfile, import_portable_bundle, render_codeowners,
    render_env_template, verify_lockfile,
};
use substrate_core::{EnvManifest, McpServerSpec, RuleSpec};
use tempfile::TempDir;

#[test]
fn iter06_portable_bundle_home_rewrite_secret_scrub_merge_and_checksum() {
    let src_home = TempDir::new().unwrap();
    let dst_home = TempDir::new().unwrap();

    // Add a skill on source machine
    let sk_dir = src_home.path().join(".agents/skills/demo");
    fs::create_dir_all(&sk_dir).unwrap();
    fs::write(sk_dir.join("SKILL.md"), "---\nname: demo\ndescription: Demo skill\n---\nBody\n").unwrap();

    let mut m = EnvManifest::default();
    let mut env_map = BTreeMap::new();
    env_map.insert("GH_TOKEN".into(), "ghp_supersecret1234567890".into()); // plaintext secret!
    env_map.insert("CUSTOM".into(), "${env:MY_EXISTING_VAR}".into());

    m.mcp_servers.insert("local_tool".into(), McpServerSpec {
        enabled: true,
        transport: None,
        command: Some(format!("{}/.local/bin/tool", src_home.path().display())),
        args: vec![format!("{}/data", src_home.path().display())],
        cwd: Some(format!("{}/work", src_home.path().display())),
        url: None,
        headers: BTreeMap::new(),
        timeout_secs: None,
        env: env_map,
        env_vars: vec![],
        enabled_tools: vec![],
        disabled_tools: vec![],
        harnesses: vec!["claude".into(), "codex".into()],
    });

    // I6-01..I6-07: Export portable bundle
    let bundle = export_portable_bundle(src_home.path(), &m);
    let srv = bundle.manifest.mcp_servers.get("local_tool").unwrap();
    assert_eq!(srv.command.as_deref(), Some("${HOME}/.local/bin/tool"));
    assert_eq!(srv.args[0], "${HOME}/data");
    assert_eq!(srv.cwd.as_deref(), Some("${HOME}/work"));
    // Zero plaintext secret!
    assert_eq!(srv.env.get("GH_TOKEN").map(|s| s.as_str()), Some("${env:GH_TOKEN}"));
    assert!(bundle.required_env_vars.contains(&"GH_TOKEN".to_string()));
    assert!(bundle.required_env_vars.contains(&"MY_EXISTING_VAR".to_string()));
    assert!(bundle.skill_hashes.contains_key("demo"));

    // Tampered checksum MUST fail import (I6-07)
    let mut tampered = bundle.clone();
    tampered.bundle_sha256 = "0000".into();
    assert!(import_portable_bundle(dst_home.path(), &tampered, None, false).is_err());

    // Merge import onto dst_home with existing local rule (I6-03, I6-08)
    let mut existing_dst = EnvManifest::default();
    existing_dst.rules.insert("dst_local".into(), RuleSpec {
        content: "Local only".into(),
        harnesses: vec!["codex".into()],
    });
    let (merged, _warns) = import_portable_bundle(dst_home.path(), &bundle, Some(&existing_dst), true).unwrap();
    assert!(merged.rules.contains_key("dst_local"));
    let dst_srv = merged.mcp_servers.get("local_tool").unwrap();
    assert_eq!(dst_srv.command.as_deref(), Some(format!("{}/.local/bin/tool", dst_home.path().display()).as_str()));

    // I6-14, I6-15: .env.example & CODEOWNERS
    let env_tpl = render_env_template(&bundle);
    assert!(env_tpl.contains("GH_TOKEN=\n"));
    let co = render_codeowners("@sec-team");
    assert!(co.contains(".mcp.json @sec-team"));
    assert!(co.contains("substrate.lock.toml @sec-team"));
}

#[test]
fn iter06_lockfile_generation_and_drift_verification() {
    let tmp = TempDir::new().unwrap();
    let mut m = EnvManifest::default();
    m.rules.insert("r1".into(), RuleSpec { content: "Rule v1".into(), harnesses: vec!["codex".into()] });

    let lock = generate_lockfile(tmp.path(), &m);
    let ok = verify_lockfile(tmp.path(), &m, &lock);
    assert!(ok.matches);

    // Mutate rule -> verify_lockfile must catch MODIFIED rule:r1
    m.rules.get_mut("r1").unwrap().content = "Rule v2".into();
    let drifted = verify_lockfile(tmp.path(), &m, &lock);
    assert!(!drifted.matches);
    assert!(drifted.diffs.iter().any(|d| d.contains("MODIFIED rule:r1")));
}
