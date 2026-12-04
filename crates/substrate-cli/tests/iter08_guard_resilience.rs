use std::collections::BTreeMap;
use std::fs;
use std::sync::Arc;
use std::time::Duration;
use substrate_adapters::ProjectionEngine;
use substrate_core::{DriftMode, EnvManifest, HookSpec, McpServerSpec};
use substrate_guard::start_drift_guard;
use tempfile::TempDir;

fn manifest_for_guard() -> EnvManifest {
    let mut m = EnvManifest::default();
    m.drift.debounce_ms = 10;
    m.drift.circuit_breaker_max_heals = 2;
    m.drift.circuit_breaker_window_secs = 10;
    m.hooks.insert(
        "claude-settings".into(),
        HookSpec {
            harness: "claude".into(),
            target_rel: ".claude/settings.json".into(),
            raw_json: r#"{"ok": true}"#.into(),
        },
    );
    m.mcp_servers.insert(
        "srv".into(),
        McpServerSpec {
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
            harnesses: vec!["claude".into()],
        },
    );
    m
}

#[test]
fn iter08_tiered_policy_precedence_and_allowlist() {
    let mut m = manifest_for_guard();
    m.drift.mode = DriftMode::AutoHeal;
    m.drift.per_harness_mode.insert("claude".into(), DriftMode::AlertOnly);
    m.drift.per_path_mode.insert(".claude/settings.json".into(), DriftMode::AutoHeal);
    m.drift.allowlist_paths.push(".claude/experimental.json".into());

    // Allowlist wins -> None
    assert_eq!(m.drift.effective_mode("claude", "/home/dev/.claude/experimental.json"), None);
    // Per-path wins over per-harness
    assert_eq!(
        m.drift.effective_mode("claude", "/home/dev/.claude/settings.json"),
        Some(DriftMode::AutoHeal)
    );
    // Per-harness wins over global
    assert_eq!(
        m.drift.effective_mode("claude", "/home/dev/.claude.json"),
        Some(DriftMode::AlertOnly)
    );
    // Global fallback
    assert_eq!(
        m.drift.effective_mode("codex", "/home/dev/.codex/config.toml"),
        Some(DriftMode::AutoHeal)
    );
}

#[test]
fn iter08_pause_resume_and_circuit_breaker_trip_and_reset() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().to_path_buf();
    let data = home.join(".substrate");
    let engine = Arc::new(ProjectionEngine::new(home.clone(), &data).unwrap());
    let manifest = manifest_for_guard();
    engine.apply(&manifest, "init").unwrap();

    let guard = start_drift_guard(engine.clone(), manifest).unwrap();
    std::thread::sleep(Duration::from_millis(60));

    // I8-07: Pause maintenance window -> tamper is NOT healed while paused!
    guard.pause(None);
    assert!(guard.status().paused);
    let target = home.join(".claude/settings.json");
    let tmp_f = home.join(".claude/.maint.tmp");
    fs::write(&tmp_f, b"MAINTENANCE_EDIT").unwrap();
    fs::rename(&tmp_f, &target).unwrap();
    std::thread::sleep(Duration::from_millis(120));
    assert_eq!(fs::read_to_string(&target).unwrap(), "MAINTENANCE_EDIT");

    // I8-09: Resume -> next tamper heals immediately
    guard.resume();
    assert!(!guard.status().paused);

    // Trigger 3 rapid tampers to trip circuit breaker (max_heals = 2)
    for i in 0..3 {
        let t = home.join(format!(".claude/.atk{}.tmp", i));
        fs::write(&t, format!("ATK_{}", i)).unwrap();
        fs::rename(&t, &target).unwrap();
        std::thread::sleep(Duration::from_millis(90));
    }

    let st = guard.status();
    assert_eq!(st.total_heals, 2, "must cap at max_heals=2 before tripping breaker");
    assert_eq!(st.tripped_breakers.len(), 1, "breaker must be tripped");

    // I8-11: Reset breakers clears tripped set
    let cleared = guard.reset_breakers();
    assert_eq!(cleared, 1);
    assert!(guard.status().tripped_breakers.is_empty());

    guard.stop();
}
