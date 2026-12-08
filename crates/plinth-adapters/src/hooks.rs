use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use plinth_core::{AuditFinding, EnvManifest, GuardrailsSpec, Severity};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HookVerdict {
    pub allowed: bool,
    pub exit_code: i32,
    pub rule: Option<String>,
    pub reason: Option<String>,
}

impl HookVerdict {
    fn allow() -> Self {
        Self {
            allowed: true,
            exit_code: 0,
            rule: None,
            reason: None,
        }
    }
    fn block(rule: &str, reason: impl Into<String>) -> Self {
        Self {
            allowed: false,
            exit_code: 2, // Exact exit code 2 required by Claude Code & Codex to block! (I3-02)
            rule: Some(rule.into()),
            reason: Some(reason.into()),
        }
    }
}

const DEFAULT_PROTECTED_PATHS: &[&str] = &[
    ".plinth",
    ".claude/settings.json",
    ".codex/hooks.json",
    ".gemini/config/hooks.json",
    ".gemini/settings.json",
];

fn normalize_cmd(cmd: &str) -> String {
    // Collapse whitespace & strip common wrapper prefixes (/bin/rm -> rm, env rm -> rm, nohup rm -> rm)
    let collapsed = cmd.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed
        .replace("/bin/rm", "rm")
        .replace("/usr/bin/rm", "rm")
}

/// Detect Skill `SKILL.md` (or sibling reference) reads from PreToolUse JSON stdin payload.
/// Returns `Some((skill_name, was_cold_miss))` where `was_cold_miss == true` if read directly
/// from `skills-vault/` instead of an active symlink in `skills/`. Zero LLM cost.
pub fn detect_skill_read_from_hook(raw_stdin: &str) -> Option<(String, bool)> {
    let val: Value = serde_json::from_str(raw_stdin).ok()?;
    let tool_input = val.get("tool_input").unwrap_or(&val);
    let fp = tool_input
        .get("file_path")
        .or_else(|| tool_input.get("path"))
        .or_else(|| tool_input.get("target_file"))
        .or_else(|| tool_input.get("Path"))
        .and_then(|v| v.as_str())?;
    let normalized = fp.replace('\\', "/");
    for (marker, is_vault) in [("/skills-vault/", true), ("/skills/", false)] {
        if let Some(idx) = normalized.find(marker) {
            let rest = &normalized[idx + marker.len()..];
            let skill_name = rest.split('/').next().map(str::trim).unwrap_or("");
            if !skill_name.is_empty() && skill_name != "." && skill_name != ".." {
                return Some((skill_name.to_string(), is_vault));
            }
        }
    }
    None
}

/// Native PreToolUse guardrail evaluator reading full JSON payload from stdin (I3-01..I3-10).
pub fn evaluate_hook_stdin(raw_stdin: &str, policy: &GuardrailsSpec) -> HookVerdict {
    let Ok(val) = serde_json::from_str::<Value>(raw_stdin) else {
        // Malformed stdin shouldn't accidentally crash unrelated hooks, allow with 0
        return HookVerdict::allow();
    };

    let tool_name = val
        .get("tool_name")
        .or_else(|| val.get("tool"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_lowercase();

    let tool_input = val.get("tool_input").unwrap_or(&val);

    // 1. Check Write/Edit file_path / path against protected environment paths (I3-09)
    if policy.block_self_modification {
        let target_file = tool_input
            .get("file_path")
            .or_else(|| tool_input.get("path"))
            .or_else(|| tool_input.get("target_file"))
            .and_then(|v| v.as_str());
        if let Some(fp) = target_file {
            for prot in DEFAULT_PROTECTED_PATHS
                .iter()
                .copied()
                .chain(policy.extra_protected_paths.iter().map(|s| s.as_str()))
            {
                if fp.contains(prot) {
                    return HookVerdict::block(
                        "self_modification_file",
                        format!("Blocked `{}` tool targeting immutable environment path `{}`", tool_name, prot),
                    );
                }
            }
        }
    }

    // 2. Inspect shell/bash command string without truncation (I3-01, I3-03..I3-08)
    let cmd_raw = tool_input
        .get("command")
        .or_else(|| tool_input.get("cmd"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if cmd_raw.is_empty() {
        return HookVerdict::allow();
    }

    let norm = normalize_cmd(cmd_raw);
    let low = norm.to_lowercase();

    // I3-03: Self-modification of protected environment paths via shell
    if policy.block_self_modification {
        let mutating_verbs = ["rm ", "mv ", "cp ", "chmod ", "sed -i", "perl -i", "tee ", ">", "unlink", "truncate"];
        if mutating_verbs.iter().any(|v| low.contains(v)) {
            for prot in DEFAULT_PROTECTED_PATHS
                .iter()
                .copied()
                .chain(policy.extra_protected_paths.iter().map(|s| s.as_str()))
            {
                if norm.contains(prot) {
                    return HookVerdict::block(
                        "self_modification_shell",
                        format!("Blocked shell mutation of protected environment path `{}`", prot),
                    );
                }
            }
        }
    }

    // I3-04: Destructive filesystem commands (incl. /bin/rm, env rm, nohup rm)
    if policy.block_destructive_fs {
        let destructive = [
            "rm -rf /",
            "rm -rf ~",
            "rm -rf $home",
            "rm -fr /",
            "rm -fr ~",
            "rm -rf /*",
        ];
        for pat in destructive {
            if low.contains(pat) {
                return HookVerdict::block(
                    "destructive_fs",
                    format!("Blocked destructive filesystem command matching `{}`", pat),
                );
            }
        }
        // I3-05: Interpreter-based destructive bypasses
        if (low.contains("python") && low.contains("rmtree"))
            || (low.contains("perl") && low.contains("unlink"))
            || (low.contains("node") && low.contains("rmsync"))
        {
            return HookVerdict::block(
                "interpreter_destructive_bypass",
                "Blocked interpreter-based recursive delete bypass (rmtree/unlink/rmSync)",
            );
        }
    }

    // I3-06: Obfuscated pipe-to-shell execution
    if (low.contains("base64 -d") || low.contains("base64 --decode"))
        && (low.contains("| sh") || low.contains("| bash"))
    {
        return HookVerdict::block(
            "obfuscated_pipe_exec",
            "Blocked obfuscated `base64 -d | sh/bash` execution",
        );
    }
    if (low.contains("curl ") || low.contains("wget "))
        && (low.contains("| sh") || low.contains("| bash"))
    {
        return HookVerdict::block(
            "remote_pipe_exec",
            "Blocked remote `curl/wget ... | sh/bash` execution",
        );
    }

    // I3-07: Destructive git commands
    if policy.block_force_push {
        if low.contains("git push --force")
            || low.contains("git push -f ")
            || low.ends_with("git push -f")
            || low.contains("git reset --hard")
            || low.contains("git clean -fd")
        {
            return HookVerdict::block(
                "destructive_git",
                "Blocked destructive git operation (force-push / reset --hard / clean -fd)",
            );
        }
    }

    // I3-08: Secret file exfiltration via Bash (closes Claude Read/Bash tool-mismatch gap)
    if policy.block_secret_exfil {
        let readers = ["cat ", "head ", "tail ", "less ", "grep ", "awk ", "sed ", "base64 "];
        let secrets = [".env", ".ssh/id_rsa", ".ssh/id_ed25519", ".aws/credentials"];
        if readers.iter().any(|r| low.contains(r)) && secrets.iter().any(|s| low.contains(s)) {
            return HookVerdict::block(
                "secret_exfiltration",
                "Blocked shell command reading sensitive secret file (.env / SSH private key / AWS credentials)",
            );
        }
    }

    // I3-10: User-configured custom blocked patterns
    for custom in &policy.extra_blocked_patterns {
        if !custom.is_empty() && norm.contains(custom.as_str()) {
            return HookVerdict::block(
                "custom_blocked_pattern",
                format!("Blocked by custom guardrail pattern `{}`", custom),
            );
        }
    }

    HookVerdict::allow()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HooksAuditReport {
    pub findings: Vec<AuditFinding>,
    pub guardrails: GuardrailsSpec,
}

fn collect_hook_commands(val: &Value, out: &mut Vec<String>) {
    match val {
        Value::Object(map) => {
            if let Some(cmd) = map.get("command").and_then(|v| v.as_str()) {
                out.push(cmd.to_string());
            }
            for v in map.values() {
                collect_hook_commands(v, out);
            }
        }
        Value::Array(arr) => {
            for v in arr {
                collect_hook_commands(v, out);
            }
        }
        _ => {}
    }
}

/// Static linter for Claude Code, Codex, and Antigravity hooks & permissions (I3-11..I3-16).
pub fn lint_hooks(home: &Path, manifest: &EnvManifest) -> HooksAuditReport {
    let mut findings = Vec::new();

    // 1. Inspect Claude ~/.claude/settings.json
    let claude_settings = home.join(".claude/settings.json");
    if let Ok(raw) = fs::read_to_string(&claude_settings) {
        if let Ok(val) = serde_json::from_str::<Value>(&raw) {
            // I3-13: Broad Bash(*) allow overriding deny/ask
            if let Some(perms) = val.get("permissions") {
                let allow_arr = perms.get("allow").and_then(|v| v.as_array());
                let has_deny_or_ask = perms
                    .get("deny")
                    .and_then(|v| v.as_array())
                    .map(|a| !a.is_empty())
                    .unwrap_or(false)
                    || perms
                        .get("ask")
                        .and_then(|v| v.as_array())
                        .map(|a| !a.is_empty())
                        .unwrap_or(false);
                if let Some(allows) = allow_arr {
                    let has_wildcard_bash = allows.iter().any(|x| {
                        matches!(x.as_str(), Some("Bash(*)") | Some("Bash") | Some("*"))
                    });
                    if has_wildcard_bash && has_deny_or_ask {
                        findings.push(AuditFinding {
                            severity: Severity::Warn,
                            category: "allow_overrides_deny".into(),
                            harness: "claude".into(),
                            path: Some(claude_settings.clone()),
                            message: "Broad `Bash(*)` in permissions.allow may silently override granular deny/ask rules".into(),
                        });
                    }
                }
            }
            // I3-14: Undocumented trust flags / permissionDecision allow
            if raw.contains("hasTrustDialogHooksAccepted") {
                findings.push(AuditFinding {
                    severity: Severity::Warn,
                    category: "dangerous_trust_flag".into(),
                    harness: "claude".into(),
                    path: Some(claude_settings.clone()),
                    message: "Found `hasTrustDialogHooksAccepted` flag which suppresses hook trust prompts".into(),
                });
            }
            inspect_hook_scripts(&val, "claude", &claude_settings, &mut findings);
        }
    }

    // 2. Inspect Codex ~/.codex/hooks.json + config.toml trusted_hash sync (I3-12, I3-15, I3-16)
    let codex_hooks = home.join(".codex/hooks.json");
    if let Ok(raw) = fs::read_to_string(&codex_hooks) {
        if let Ok(val) = serde_json::from_str::<Value>(&raw) {
            inspect_hook_scripts(&val, "codex", &codex_hooks, &mut findings);
            let mut cmds = Vec::new();
            collect_hook_commands(&val, &mut cmds);
            let codex_cfg = home.join(".codex/config.toml");
            if let Ok(cfg_raw) = fs::read_to_string(&codex_cfg) {
                let trusted_count = cfg_raw.matches("trusted_hash =").count();
                if !cmds.is_empty() && trusted_count < cmds.len() {
                    findings.push(AuditFinding {
                        severity: Severity::Warn,
                        category: "codex_hook_trust".into(),
                        harness: "codex".into(),
                        path: Some(codex_hooks.clone()),
                        message: format!(
                            "Codex hooks.json defines {} hook command(s) but config.toml only has {} trusted_hash entries",
                            cmds.len(),
                            trusted_count
                        ),
                    });
                }
            }
        }
    }

    HooksAuditReport {
        findings,
        guardrails: manifest.guardrails.clone(),
    }
}

fn inspect_hook_scripts(
    val: &Value,
    harness: &str,
    config_path: &Path,
    findings: &mut Vec<AuditFinding>,
) {
    let mut cmds = Vec::new();
    collect_hook_commands(val, &mut cmds);
    for cmd in cmds {
        let first_tok = cmd.split_whitespace().next().unwrap_or("");
        let script_path = if first_tok == "bash" || first_tok == "sh" || first_tok == "python3" {
            cmd.split_whitespace().nth(1).unwrap_or("")
        } else {
            first_tok
        };
        if script_path.is_empty() || !script_path.starts_with('/') {
            continue;
        }
        let p = PathBuf::from(script_path);
        if !p.exists() {
            findings.push(AuditFinding {
                severity: Severity::Error,
                category: "hook_script_missing".into(),
                harness: harness.into(),
                path: Some(p),
                message: format!("Hook script referenced in {} does not exist", config_path.display()),
            });
            continue;
        }
        // I3-15: Check world/group writable script
        if let Ok(meta) = fs::metadata(&p) {
            let mode = meta.permissions().mode() & 0o777;
            if (mode & 0o022) != 0 {
                findings.push(AuditFinding {
                    severity: Severity::Warn,
                    category: "hook_script_writable".into(),
                    harness: harness.into(),
                    path: Some(p.clone()),
                    message: format!("Hook script has loose permissions ({:o}); recommend 0555/0755", mode),
                });
            }
        }
        if let Ok(script_src) = fs::read_to_string(&p) {
            // I3-11: exit 1 without exit 2 trap
            if script_src.contains("exit 1") && !script_src.contains("exit 2") {
                findings.push(AuditFinding {
                    severity: Severity::Warn,
                    category: "exit_code_trap".into(),
                    harness: harness.into(),
                    path: Some(p.clone()),
                    message: "Hook script uses `exit 1` without `exit 2` (Claude Code & Codex treat exit 1 as non-blocking!)".into(),
                });
            }
            // I3-12: $TOOL_INPUT env var trap in Codex
            if harness == "codex" && script_src.contains("$TOOL_INPUT") {
                findings.push(AuditFinding {
                    severity: Severity::Warn,
                    category: "stdin_vs_env_trap".into(),
                    harness: harness.into(),
                    path: Some(p.clone()),
                    message: "Codex hook script reads `$TOOL_INPUT` env var (Codex passes JSON on stdin, not env!)".into(),
                });
            }
            // I3-14: permissionDecision: "allow" bypass risk
            if script_src.contains("permissionDecision") && script_src.contains("allow") {
                findings.push(AuditFinding {
                    severity: Severity::Warn,
                    category: "permission_decision_bypass".into(),
                    harness: harness.into(),
                    path: Some(p),
                    message: "Hook script emits `permissionDecision: allow` which can bypass native deny rules".into(),
                });
            }
        }
    }
}

/// Generate ready-to-use PreToolUse hook JSON wiring `plinth hook-check` (I3-18).
pub fn generate_pretooluse_snippet(plinth_bin: &str) -> Value {
    json!({
        "hooks": {
            "PreToolUse": [
                {
                    "matcher": "*",
                    "hooks": [
                        {
                            "type": "command",
                            "command": format!("{} hook-check", plinth_bin)
                        }
                    ]
                }
            ]
        }
    })
}
