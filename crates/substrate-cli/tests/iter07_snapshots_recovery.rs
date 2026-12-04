use std::collections::BTreeMap;
use std::fs;
use substrate_adapters::ProjectionEngine;
use substrate_core::{EnvManifest, McpServerSpec, RuleSpec};
use tempfile::TempDir;

fn sample_manifest(rule_body: &str) -> EnvManifest {
    let mut m = EnvManifest::default();
    m.mcp_servers.insert("srv".into(), McpServerSpec {
        enabled: true,
        transport: None,
        command: Some("/usr/bin/echo".into()),
        args: vec!["hi".into()],
        cwd: None,
        url: None,
        headers: BTreeMap::new(),
        timeout_secs: None,
        env: BTreeMap::new(),
        env_vars: vec![],
        enabled_tools: vec![],
        disabled_tools: vec![],
        harnesses: vec!["claude".into(), "codex".into()],
    });
    m.rules.insert("r1".into(), RuleSpec {
        content: rule_body.into(),
        harnesses: vec!["codex".into()],
    });
    m
}

#[test]
fn iter07_selective_rollback_dry_run_pre_rb_safety_and_snapshot_diff() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().to_path_buf();
    let data = home.join(".substrate");
    fs::create_dir_all(home.join(".codex")).unwrap();
    fs::write(home.join(".claude.json"), r#"{"mcpServers":{"orig":{"command":"a"}}}"#).unwrap();
    fs::write(home.join(".codex/config.toml"), "model = \"m1\"\n[mcp_servers.orig]\ncommand = \"a\"\n").unwrap();

    let engine = ProjectionEngine::new(home.clone(), &data).unwrap();
    let m1 = sample_manifest("Rule v1\n");
    let app1 = engine.apply(&m1, "apply_v1").unwrap();
    let snap1 = app1.snapshot_id.unwrap();

    // I7-07: Snapshot diff shows modified files
    let diffs = engine.snapshot_diff(&snap1).unwrap();
    assert!(diffs.iter().any(|d| d.status == "modified"));

    // I7-06: Dry-run rollback does not mutate disk
    let dry = engine.rollback_filtered(Some(&snap1), Some("claude"), None, true).unwrap();
    assert_eq!(dry.restored_files, 1);
    assert!(fs::read_to_string(home.join(".claude.json")).unwrap().contains("srv"));

    // I7-04 + I7-03: Selective rollback ONLY claude -> codex stays on v1, and pre-rb safety snapshot is created!
    let snaps_before = engine.db.list_snapshots(50).unwrap().len();
    let rb = engine.rollback_filtered(Some(&snap1), Some("claude"), None, false).unwrap();
    assert_eq!(rb.restored_files, 1);
    assert!(fs::read_to_string(home.join(".claude.json")).unwrap().contains("orig"));
    assert!(fs::read_to_string(home.join(".codex/config.toml")).unwrap().contains("[mcp_servers.srv]"));
    let snaps_after = engine.db.list_snapshots(50).unwrap().len();
    assert_eq!(snaps_after, snaps_before + 1, "pre-rollback safety snapshot must be created");
}

#[test]
fn iter07_verified_snapshot_rejects_corrupt_and_gc_reclaims_orphan_blobs() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().to_path_buf();
    let data = home.join(".substrate");
    let engine = ProjectionEngine::new(home.clone(), &data).unwrap();

    let m1 = sample_manifest("Rule v1\n");
    engine.apply(&m1, "v1").unwrap();
    let m2 = sample_manifest("Rule v2\n");
    engine.apply(&m2, "v2").unwrap();
    let m3 = sample_manifest("Rule v3\n");
    engine.apply(&m3, "v3").unwrap();

    // Put an orphan blob directly into CAS store
    let _orphan = engine.store.put(b"ORPHAN_UNUSED_DATA", "txt").unwrap();

    // I7-09..I7-12: GC with keep_snapshots=1 prunes old snapshots and reclaims unreferenced blobs
    let gc_dry = engine.gc(1, true).unwrap();
    assert!(gc_dry.pruned_snapshots >= 2);
    assert!(gc_dry.removed_blobs >= 1);

    let gc_real = engine.gc(1, false).unwrap();
    assert!(gc_real.removed_blobs >= 1);
    assert!(gc_real.reclaimed_bytes > 0);
    // Remaining snapshots >= 1 (safety guardrail I7-10)
    assert_eq!(engine.db.list_snapshots(50).unwrap().len(), 1);
    // Live v3 AGENTS.md symlink is STILL intact!
    assert_eq!(fs::read_to_string(home.join(".codex/AGENTS.md")).unwrap(), "<!-- substrate:rule:r1 -->\nRule v3\n");

    // I7-02: Verified manual snapshot refuses corrupted JSON
    fs::write(home.join(".claude.json"), "{ broken json").unwrap();
    assert!(engine.create_manual_snapshot(&m3, "check", true).is_err());
}

#[test]
fn iter07_disaster_salvage_restores_newest_valid_claude_json() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().to_path_buf();
    let data = home.join(".substrate");
    let backups = home.join(".claude/backups");
    fs::create_dir_all(&backups).unwrap();

    fs::write(home.join(".claude.json"), "{CORRUPTED_BY_RACE").unwrap();
    fs::write(backups.join(".claude.json.backup.1"), "{ALSO_CORRUPT").unwrap();
    fs::write(backups.join(".claude.json.backup.2"), r#"{"installMethod":"native","mcpServers":{}}"#).unwrap();

    let engine = ProjectionEngine::new(home.clone(), &data).unwrap();
    let cands = engine.salvage_candidates();
    assert_eq!(cands.len(), 2);

    let restored_from = engine.salvage_claude_json().unwrap();
    assert!(restored_from.to_string_lossy().contains("backup.2"));
    let live = fs::read_to_string(home.join(".claude.json")).unwrap();
    assert!(live.contains("installMethod"));
}
