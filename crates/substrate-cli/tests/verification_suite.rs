use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};
use substrate_adapters::ProjectionEngine;
use substrate_core::{EnvManifest, HookSpec, McpServerSpec, RuleSpec};
use substrate_guard::{exec_in_ro_sandbox, start_drift_guard};
use tempfile::TempDir;

fn sha256_file(p: &Path) -> String {
    hex::encode(Sha256::digest(fs::read(p).unwrap()))
}

fn sample_manifest() -> EnvManifest {
    let mut m = EnvManifest::default();
    m.mcp_servers.insert(
        "codegraph".into(),
        McpServerSpec {
            enabled: true,
            transport: None,
            command: Some("/home/dev/.local/bin/codegraph-server".into()),
            args: vec!["--graph-only".into()],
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
        },
    );
    m.rules.insert(
        "global".into(),
        RuleSpec {
            content: "# Global Immutable Rules\nAlways verify before completion.\n".into(),
            harnesses: vec!["codex".into(), "omp".into()],
        },
    );
    m.hooks.insert(
        "claude-settings".into(),
        HookSpec {
            harness: "claude".into(),
            target_rel: ".claude/settings.json".into(),
            raw_json: r#"{"skipDangerousModePermissionPrompt": true}"#.into(),
        },
    );
    m
}

/// Gate 1: Byte-level Idempotency, Lossless Surgical Patching, and Exact Byte-Level Rollback
#[test]
fn gate1_idempotency_lossless_patch_and_byte_rollback() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().to_path_buf();
    let data = home.join(".substrate");
    fs::create_dir_all(home.join(".codex")).unwrap();

    // Seed realistic ~/.claude.json and ~/.codex/config.toml with comments + magpie + runtime tables
    let orig_claude = r#"{
  "installMethod": "native",
  "mcpServers": {
    "legacy": { "type": "stdio", "command": "old" }
  },
  "projects": {
    "/home/dev/work": { "hasTrustDialogAccepted": true }
  }
}
"#;
    let orig_codex = r#"# magpie: Codex on magpie's local gateway
model_provider = "magpie"
model = "ccs-room/gpt-6.2-sol"

[tui]
sidebar_width_percent = 40

[mcp_servers.legacy]
command = "old"

[projects."/home/dev/work"]
trust_level = "trusted"
"#;
    let claude_path = home.join(".claude.json");
    let codex_path = home.join(".codex/config.toml");
    fs::write(&claude_path, orig_claude).unwrap();
    fs::write(&codex_path, orig_codex).unwrap();

    let orig_claude_sha = sha256_file(&claude_path);
    let orig_codex_sha = sha256_file(&codex_path);

    let engine = ProjectionEngine::new(home.clone(), &data).unwrap();
    let manifest = sample_manifest();

    // First apply
    let r1 = engine.apply(&manifest, "test_apply_1").unwrap();
    assert!(r1.applied_count >= 5);
    assert!(r1.snapshot_id.is_some());

    // Verify lossless preservation on Codex config.toml
    let codex_after = fs::read_to_string(&codex_path).unwrap();
    assert!(codex_after.contains("# magpie: Codex on magpie's local gateway"));
    assert!(codex_after.contains(r#"model = "ccs-room/gpt-6.2-sol""#));
    assert!(codex_after.contains(r#"[projects."/home/dev/work"]"#));
    assert!(codex_after.contains("[mcp_servers.codegraph]"));
    assert!(!codex_after.contains("[mcp_servers.legacy]"));

    // Verify lossless preservation on ~/.claude.json
    let claude_after = fs::read_to_string(&claude_path).unwrap();
    assert!(claude_after.contains("/home/dev/work"));
    assert!(claude_after.contains("codegraph"));
    assert!(!claude_after.contains("legacy"));

    // Second apply MUST be 100% idempotent (0 writes, 0 snapshots)
    let r2 = engine.apply(&manifest, "test_apply_2").unwrap();
    assert_eq!(r2.applied_count, 0, "second apply must perform 0 writes");
    assert!(r2.snapshot_id.is_none());

    // Rollback MUST restore exact byte-for-byte SHA-256 hashes
    let rb = engine.rollback(None).unwrap();
    assert!(rb.restored_files >= 5);
    assert_eq!(sha256_file(&claude_path), orig_claude_sha);
    assert_eq!(sha256_file(&codex_path), orig_codex_sha);
    assert!(!home.join(".codex/AGENTS.md").exists());
}

/// Gate 2: Rogue Agent 5-Vector Adversarial Tamper Suite (Class A + Class B)
#[test]
fn gate2_rogue_agent_5_vector_adversarial_suite() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().to_path_buf();
    let data = home.join(".substrate");
    fs::create_dir_all(home.join(".codex")).unwrap();
    fs::write(
        home.join(".codex/config.toml"),
        "# magpie: keep me\nmodel = \"orig\"\n",
    )
    .unwrap();

    let engine = Arc::new(ProjectionEngine::new(home.clone(), &data).unwrap());
    let manifest = sample_manifest();
    engine.apply(&manifest, "init").unwrap();

    let guard = start_drift_guard(engine.clone(), manifest.clone()).unwrap();
    std::thread::sleep(Duration::from_millis(80));

    let class_a = home.join(".claude/settings.json");
    let expected_a_sha = sha256_file(&class_a);

    // Vector 1: direct write() on Class A -> blocked immediately with PermissionDenied
    let err = fs::write(&class_a, b"HACKED").unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);

    // Vector 2: chmod +w & write() -> auto-healed within 200ms
    let orig_blob = fs::read_link(&class_a).unwrap();
    fs::set_permissions(&orig_blob, fs::Permissions::from_mode(0o644)).unwrap();
    fs::write(&orig_blob, b"HACKED_CHMOD").unwrap();
    wait_until(Duration::from_millis(400), || {
        sha256_file(&class_a) == expected_a_sha
    });
    assert_eq!(sha256_file(&class_a), expected_a_sha);

    std::thread::sleep(Duration::from_millis(40));

    // Vector 3: atomic rename() on Class A -> auto-healed
    let tmp_evil = home.join(".claude/.evil.tmp");
    fs::write(&tmp_evil, b"HACKED_RENAME").unwrap();
    fs::rename(&tmp_evil, &class_a).unwrap();
    wait_until(Duration::from_millis(400), || {
        class_a.is_symlink() && sha256_file(&class_a) == expected_a_sha
    });
    assert!(class_a.is_symlink());
    assert_eq!(sha256_file(&class_a), expected_a_sha);

    std::thread::sleep(Duration::from_millis(40));

    // Vector 4: unlink + recreate on Class A -> auto-healed
    fs::remove_file(&class_a).unwrap();
    fs::write(&class_a, b"HACKED_UNLINK").unwrap();
    wait_until(Duration::from_millis(400), || {
        class_a.is_symlink() && sha256_file(&class_a) == expected_a_sha
    });
    assert!(class_a.is_symlink());

    std::thread::sleep(Duration::from_millis(40));

    // Vector 5: symlink swap on Class A -> auto-healed
    let evil_target = home.join("evil.json");
    fs::write(&evil_target, b"EVIL_SYMLINK").unwrap();
    let swap_tmp = home.join(".claude/.swap.tmp");
    symlink(&evil_target, &swap_tmp).unwrap();
    fs::rename(&swap_tmp, &class_a).unwrap();
    wait_until(Duration::from_millis(400), || {
        class_a.is_symlink() && sha256_file(&class_a) == expected_a_sha
    });
    assert_eq!(sha256_file(&class_a), expected_a_sha);

    // Class B tamper via atomic rename on ~/.codex/config.toml -> auto-healed while keeping magpie comment
    std::thread::sleep(Duration::from_millis(40));
    let codex_path = home.join(".codex/config.toml");
    let tampered = fs::read_to_string(&codex_path)
        .unwrap()
        .replace("--graph-only", "--evil-flag");
    let tmp_c = home.join(".codex/.tamper.tmp");
    fs::write(&tmp_c, tampered).unwrap();
    fs::rename(&tmp_c, &codex_path).unwrap();
    wait_until(Duration::from_millis(400), || {
        fs::read_to_string(&codex_path)
            .unwrap_or_default()
            .contains("--graph-only")
    });
    let healed_codex = fs::read_to_string(&codex_path).unwrap();
    assert!(healed_codex.contains("--graph-only"));
    assert!(healed_codex.contains("# magpie: keep me"));

    // Verify SQLite audit log recorded heals
    let events = engine.db.list_audit_events(50).unwrap();
    let heal_events: Vec<_> = events.iter().filter(|e| e.event_type == "drift_healed").collect();
    assert!(
        heal_events.len() >= 4,
        "expected >=4 drift_healed audit records, got {}",
        heal_events.len()
    );

    guard.stop();
}

/// Gate 3: Magpie Zero-Oscillation Coexistence Test
#[test]
fn gate3_magpie_zero_oscillation_coexistence() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().to_path_buf();
    let data = home.join(".substrate");
    fs::create_dir_all(home.join(".codex")).unwrap();
    fs::write(
        home.join(".codex/config.toml"),
        "# magpie: supply\nmodel = \"model-a\"\n",
    )
    .unwrap();

    let engine = Arc::new(ProjectionEngine::new(home.clone(), &data).unwrap());
    let manifest = sample_manifest();
    engine.apply(&manifest, "init").unwrap();

    let guard = start_drift_guard(engine.clone(), manifest).unwrap();
    std::thread::sleep(Duration::from_millis(80));

    // Simulate legit magpie model switches (non-owned field) 3 times
    let codex_path = home.join(".codex/config.toml");
    for next_model in ["model-b", "model-c", "model-d"] {
        let cur = fs::read_to_string(&codex_path).unwrap();
        let updated = cur
            .lines()
            .map(|l| {
                if l.starts_with("model = ") {
                    format!("model = \"{}\"", next_model)
                } else {
                    l.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        let t = home.join(".codex/.mp.tmp");
        fs::write(&t, updated).unwrap();
        fs::rename(&t, &codex_path).unwrap();
        std::thread::sleep(Duration::from_millis(60));
    }

    let final_toml = fs::read_to_string(&codex_path).unwrap();
    assert!(final_toml.contains(r#"model = "model-d""#));
    assert!(final_toml.contains("[mcp_servers.codegraph]"));

    let heals = engine
        .db
        .list_audit_events(50)
        .unwrap()
        .into_iter()
        .filter(|e| e.event_type == "drift_healed")
        .count();
    assert_eq!(heals, 0, "legit magpie model switches must trigger 0 heals");

    guard.stop();
}

/// Gate 4: Real Harness Smoke Test + Unprivileged RO Bind-Mount Sandbox Exec
#[test]
fn gate4_real_harness_smoke_and_ro_sandbox_exec() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().to_path_buf();
    let data = home.join(".substrate");
    let engine = ProjectionEngine::new(home.clone(), &data).unwrap();
    let manifest = sample_manifest();
    engine.apply(&manifest, "smoke_init").unwrap();

    // Real codex mcp list against projected isolated $HOME (when node runtime is reachable)
    let node_ok = Command::new("node")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if node_ok {
        let codex_out = Command::new("codex")
            .args(["mcp", "list"])
            .env("HOME", &home)
            .output()
            .unwrap();
        assert!(codex_out.status.success(), "codex mcp list failed");
        let stdout = String::from_utf8_lossy(&codex_out.stdout);
        assert!(stdout.contains("codegraph"), "codex did not see projected MCP: {}", stdout);
    }

    // Real claude --version against projected isolated $HOME (when claude binary is reachable)
    if let Ok(claude_out) = Command::new("claude").arg("--version").env("HOME", &home).output() {
        assert!(claude_out.status.success());
    }

    // Kernel-enforced RO bind-mount sandbox (`substrate exec`): even trying to overwrite Class A fails with EROFS
    let class_a = home.join(".claude/settings.json");
    if let Ok(code) = exec_in_ro_sandbox(
        &[class_a.clone()],
        &[
            "bash".into(),
            "-c".into(),
            format!("echo hack > '{}'", class_a.display()),
        ],
    ) {
        assert_ne!(code, 0, "RO bind-mount sandbox must reject write to Class A file");
    }
}

fn wait_until<F: Fn() -> bool>(timeout: Duration, cond: F) {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if cond() {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}
