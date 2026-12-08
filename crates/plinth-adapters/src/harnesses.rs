use crate::hooks::lint_hooks;
use crate::magpie::inspect_magpie;
use crate::mcp_health::{check_mcp_health, HealthStatus};
use crate::patcher::canonical_json_value_hash;
use crate::skills::scan_skills;
use anyhow::Result;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use plinth_core::{
    detect_plaintext_secret, extract_env_refs, resolve_env_refs, AuditFinding, AuditReport,
    CasStore, ContextBudgetReport, EnvManifest, HarnessBudget, HookSpec, McpServerSpec,
    McpTransport, PatchFormat, ProjectedTarget, ResourceClass, RuleSpec, Severity,
};

fn build_mcp_json_for_harness(manifest: &EnvManifest, harness: &str) -> Value {
    let mut map = Map::new();
    for (name, spec) in &manifest.mcp_servers {
        if !spec.enabled {
            continue;
        }
        if !spec.harnesses.iter().any(|h| h == harness || h == "*") {
            continue;
        }
        let mut obj = Map::new();
        let transport = spec.inferred_transport();

        if let Some(url) = &spec.url {
            let (resolved_url, _) = resolve_env_refs(url);
            if harness == "claude" {
                let t_str = match transport {
                    McpTransport::Sse => "sse",
                    _ => "http",
                };
                obj.insert("type".into(), Value::String(t_str.into()));
            }
            obj.insert("url".into(), Value::String(resolved_url));
        } else if let Some(cmd) = &spec.command {
            if harness == "claude" {
                obj.insert("type".into(), Value::String("stdio".into()));
            }
            obj.insert("command".into(), Value::String(cmd.clone()));
            if !spec.args.is_empty() {
                obj.insert(
                    "args".into(),
                    Value::Array(spec.args.iter().map(|a| Value::String(a.clone())).collect()),
                );
            }
            if let Some(cwd) = &spec.cwd {
                obj.insert("cwd".into(), Value::String(cwd.clone()));
            }
        }

        // HTTP headers (I1-06)
        if !spec.headers.is_empty() {
            let mut hm = Map::new();
            for (k, v) in &spec.headers {
                let (rv, _) = resolve_env_refs(v);
                hm.insert(k.clone(), Value::String(rv));
            }
            let header_key = if harness == "codex" {
                "http_headers"
            } else {
                "headers"
            };
            obj.insert(header_key.into(), Value::Object(hm));
        }

        // Timeout mapping (I1-09)
        if let Some(t) = spec.timeout_secs {
            let tk = if harness == "codex" {
                "startup_timeout_sec"
            } else {
                "timeout"
            };
            obj.insert(tk.into(), Value::Number(t.into()));
        }

        // Env & Codex env_vars auto-promotion (I1-03, I1-11)
        let mut promoted_codex_vars: BTreeSet<String> = spec.env_vars.iter().cloned().collect();
        if !spec.env.is_empty() {
            let mut em = Map::new();
            for (k, v) in &spec.env {
                let refs = extract_env_refs(v);
                // If Codex and value is pure `${env:KEY}` matching env key, promote to native `env_vars` (zero plaintext on disk!)
                if harness == "codex" && refs.len() == 1 && v.trim() == format!("${{env:{}}}", refs[0]) {
                    promoted_codex_vars.insert(refs[0].clone());
                } else {
                    let (rv, _) = resolve_env_refs(v);
                    em.insert(k.clone(), Value::String(rv));
                }
            }
            if !em.is_empty() {
                obj.insert("env".into(), Value::Object(em));
            }
        }

        if harness == "codex" {
            if !promoted_codex_vars.is_empty() {
                obj.insert(
                    "env_vars".into(),
                    Value::Array(promoted_codex_vars.into_iter().map(Value::String).collect()),
                );
            }
            if !spec.enabled_tools.is_empty() {
                obj.insert(
                    "enabled_tools".into(),
                    Value::Array(spec.enabled_tools.iter().map(|a| Value::String(a.clone())).collect()),
                );
            }
            if !spec.disabled_tools.is_empty() {
                obj.insert(
                    "disabled_tools".into(),
                    Value::Array(spec.disabled_tools.iter().map(|a| Value::String(a.clone())).collect()),
                );
            }
        }
        map.insert(name.clone(), Value::Object(obj));
    }
    Value::Object(map)
}

fn concat_rules_for_harness(manifest: &EnvManifest, harness: &str) -> Option<String> {
    let mut parts = Vec::new();
    for (name, spec) in &manifest.rules {
        if spec.harnesses.iter().any(|h| h == harness || h == "*") {
            parts.push(format!("<!-- plinth:rule:{} -->\n{}", name, spec.content.trim_end()));
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(format!("{}\n", parts.join("\n\n")))
    }
}

/// Compile the declarative manifest into concrete Class A / Class B ProjectedTargets
/// for the 5 Phase-1 harnesses: claude, codex, antigravity, pi, omp.
pub fn compile_targets(home: &Path, manifest: &EnvManifest) -> Result<Vec<ProjectedTarget>> {
    let mut resolved = manifest.resolved(None);
    let declared_mcp_source = if manifest.gateway.enabled {
        let mut union_harnesses: BTreeSet<String> = BTreeSet::new();
        for spec in manifest.mcp_servers.values() {
            for h in &spec.harnesses {
                union_harnesses.insert(h.clone());
            }
        }
        let harnesses: Vec<String> = if union_harnesses.is_empty() {
            vec![
                "claude".into(),
                "codex".into(),
                "antigravity".into(),
                "omp".into(),
            ]
        } else {
            union_harnesses.into_iter().collect()
        };
        let cmd = manifest
            .gateway
            .binary_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("plinth")
            .to_string();
        let mut gw_map = BTreeMap::new();
        gw_map.insert(
            "plinth".into(),
            McpServerSpec {
                enabled: true,
                transport: Some(McpTransport::Stdio),
                command: Some(cmd),
                args: vec!["mcp-serve".into()],
                cwd: None,
                url: None,
                headers: BTreeMap::new(),
                timeout_secs: None,
                env: BTreeMap::new(),
                env_vars: Vec::new(),
                enabled_tools: Vec::new(),
                disabled_tools: Vec::new(),
                harnesses,
            },
        );
        resolved.mcp_servers = gw_map.clone();
        gw_map
    } else {
        manifest.mcp_servers.clone()
    };
    let mut targets = Vec::new();

    // 1. Claude Code — ~/.claude.json (Class B: owns `mcpServers`)
    let claude_mcp = build_mcp_json_for_harness(&resolved, "claude");
    let has_claude_declared = declared_mcp_source
        .values()
        .any(|s| s.harnesses.iter().any(|h| h == "claude" || h == "*"));
    let claude_path = home.join(".claude.json");
    if !claude_mcp.as_object().map(|m| m.is_empty()).unwrap_or(true)
        || (has_claude_declared && claude_path.exists())
    {
        targets.push(ProjectedTarget {
            harness: "claude".into(),
            target_path: claude_path,
            class: ResourceClass::ClassB,
            format: PatchFormat::JsonTopKey("mcpServers".into()),
            canonical_hash: canonical_json_value_hash(&claude_mcp),
            desired_payload: serde_json::to_string_pretty(&claude_mcp)?,
            ext: "json".into(),
            description: "Claude Code MCP servers (field-level owned `mcpServers`)".into(),
        });
    }

    // Claude Code Rules — ~/.claude/CLAUDE.md (Class A)
    if let Some(rules_md) = concat_rules_for_harness(&resolved, "claude") {
        targets.push(ProjectedTarget {
            harness: "claude".into(),
            target_path: home.join(".claude/CLAUDE.md"),
            class: ResourceClass::ClassA,
            format: PatchFormat::RawBytes,
            canonical_hash: CasStore::sha256_bytes(rules_md.as_bytes()),
            desired_payload: rules_md,
            ext: "md".into(),
            description: "Claude Code global CLAUDE.md rules (immutable symlink)".into(),
        });
    }

    // 2. Codex — ~/.codex/config.toml (Class B: owns `mcp_servers`)
    let codex_mcp = build_mcp_json_for_harness(&resolved, "codex");
    let has_codex_declared = declared_mcp_source
        .values()
        .any(|s| s.harnesses.iter().any(|h| h == "codex" || h == "*"));
    let codex_path = home.join(".codex/config.toml");
    if !codex_mcp.as_object().map(|m| m.is_empty()).unwrap_or(true)
        || (has_codex_declared && codex_path.exists())
    {
        targets.push(ProjectedTarget {
            harness: "codex".into(),
            target_path: codex_path,
            class: ResourceClass::ClassB,
            format: PatchFormat::TomlTable("mcp_servers".into()),
            canonical_hash: canonical_json_value_hash(&codex_mcp),
            desired_payload: serde_json::to_string_pretty(&codex_mcp)?,
            ext: "toml".into(),
            description: "Codex MCP servers (CST field-level owned `[mcp_servers.*]`)".into(),
        });
    }

    // Codex Rules — ~/.codex/AGENTS.md (Class A)
    if let Some(rules_md) = concat_rules_for_harness(&resolved, "codex") {
        targets.push(ProjectedTarget {
            harness: "codex".into(),
            target_path: home.join(".codex/AGENTS.md"),
            class: ResourceClass::ClassA,
            format: PatchFormat::RawBytes,
            canonical_hash: CasStore::sha256_bytes(rules_md.as_bytes()),
            desired_payload: rules_md,
            ext: "md".into(),
            description: "Codex global AGENTS.md rules (immutable symlink)".into(),
        });
    }

    // 3. Antigravity (agy) — ~/.gemini/config/mcp_config.json (Class A)
    let agy_mcp = build_mcp_json_for_harness(&resolved, "antigravity");
    let has_agy_declared = declared_mcp_source
        .values()
        .any(|s| s.harnesses.iter().any(|h| h == "antigravity" || h == "*"));
    let agy_path = home.join(".gemini/config/mcp_config.json");
    if !agy_mcp.as_object().map(|m| m.is_empty()).unwrap_or(true)
        || (has_agy_declared && (agy_path.exists() || agy_path.is_symlink()))
    {
        let mut wrapper = Map::new();
        wrapper.insert("mcpServers".into(), agy_mcp);
        let body = format!("{}\n", serde_json::to_string_pretty(&Value::Object(wrapper))?);
        targets.push(ProjectedTarget {
            harness: "antigravity".into(),
            target_path: agy_path,
            class: ResourceClass::ClassA,
            format: PatchFormat::RawBytes,
            canonical_hash: CasStore::sha256_bytes(body.as_bytes()),
            desired_payload: body,
            ext: "json".into(),
            description: "Antigravity MCP config (immutable symlink)".into(),
        });
    }
    if let Some(rules_md) = concat_rules_for_harness(&resolved, "antigravity") {
        targets.push(ProjectedTarget {
            harness: "antigravity".into(),
            target_path: home.join(".gemini/config/AGENTS.md"),
            class: ResourceClass::ClassA,
            format: PatchFormat::RawBytes,
            canonical_hash: CasStore::sha256_bytes(rules_md.as_bytes()),
            desired_payload: rules_md,
            ext: "md".into(),
            description: "Antigravity global AGENTS.md rules (immutable symlink)".into(),
        });
    }

    // 4. oh-my-pi (omp) — ~/.omp/agent/mcp.json (Class A) & AGENTS.md (Class A)
    let omp_mcp = build_mcp_json_for_harness(&resolved, "omp");
    let has_omp_declared = declared_mcp_source
        .values()
        .any(|s| s.harnesses.iter().any(|h| h == "omp" || h == "*"));
    let omp_path = home.join(".omp/agent/mcp.json");
    if !omp_mcp.as_object().map(|m| m.is_empty()).unwrap_or(true)
        || (has_omp_declared && (omp_path.exists() || omp_path.is_symlink()))
    {
        let mut wrapper = Map::new();
        wrapper.insert("mcpServers".into(), omp_mcp);
        let body = format!("{}\n", serde_json::to_string_pretty(&Value::Object(wrapper))?);
        targets.push(ProjectedTarget {
            harness: "omp".into(),
            target_path: omp_path,
            class: ResourceClass::ClassA,
            format: PatchFormat::RawBytes,
            canonical_hash: CasStore::sha256_bytes(body.as_bytes()),
            desired_payload: body,
            ext: "json".into(),
            description: "oh-my-pi MCP config (immutable symlink)".into(),
        });
    }
    if let Some(rules_md) = concat_rules_for_harness(&resolved, "omp") {
        targets.push(ProjectedTarget {
            harness: "omp".into(),
            target_path: home.join(".omp/agent/AGENTS.md"),
            class: ResourceClass::ClassA,
            format: PatchFormat::RawBytes,
            canonical_hash: CasStore::sha256_bytes(rules_md.as_bytes()),
            desired_payload: rules_md,
            ext: "md".into(),
            description: "oh-my-pi global AGENTS.md rules (immutable symlink)".into(),
        });
    }

    // 5. Explicit Hooks (Class A) across any harness
    for (hook_name, spec) in &resolved.hooks {
        let mut body = spec.raw_json.clone();
        if !body.ends_with('\n') {
            body.push('\n');
        }
        targets.push(ProjectedTarget {
            harness: spec.harness.clone(),
            target_path: home.join(&spec.target_rel),
            class: ResourceClass::ClassA,
            format: PatchFormat::RawBytes,
            canonical_hash: CasStore::sha256_bytes(body.as_bytes()),
            desired_payload: body,
            ext: "json".into(),
            description: format!("Managed hooks `{}` (immutable symlink)", hook_name),
        });
    }

    Ok(targets)
}

fn sanitize_imported_map(raw_map: Option<&Map<String, Value>>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if let Some(m) = raw_map {
        for (k, v) in m {
            if let Some(s) = v.as_str() {
                if detect_plaintext_secret(s).is_some() {
                    let var_name = k
                        .chars()
                        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_uppercase() } else { '_' })
                        .collect::<String>();
                    out.insert(k.clone(), format!("${{env:{}}}", var_name));
                } else {
                    out.insert(k.clone(), s.to_string());
                }
            }
        }
    }
    out
}

fn import_json_mcp_file(manifest: &mut EnvManifest, path: &Path, harness: &str) {
    let Ok(raw) = fs::read_to_string(path) else { return };
    let Ok(Value::Object(root)) = serde_json::from_str::<Value>(&raw) else { return };
    let Some(Value::Object(servers)) = root.get("mcpServers") else { return };
    for (name, v) in servers {
        let entry = manifest
            .mcp_servers
            .entry(name.clone())
            .or_insert_with(|| McpServerSpec {
                enabled: true,
                transport: None,
                command: v.get("command").and_then(|x| x.as_str()).map(String::from),
                args: v
                    .get("args")
                    .and_then(|x| x.as_array())
                    .map(|arr| arr.iter().filter_map(|s| s.as_str().map(String::from)).collect())
                    .unwrap_or_default(),
                cwd: v.get("cwd").and_then(|x| x.as_str()).map(String::from),
                url: v.get("url").and_then(|x| x.as_str()).map(String::from),
                headers: sanitize_imported_map(v.get("headers").and_then(|x| x.as_object())),
                timeout_secs: v.get("timeout").and_then(|x| x.as_u64()),
                env: sanitize_imported_map(v.get("env").and_then(|x| x.as_object())),
                env_vars: vec![],
                enabled_tools: vec![],
                disabled_tools: vec![],
                harnesses: vec![],
            });
        if !entry.harnesses.contains(&harness.to_string()) {
            entry.harnesses.push(harness.into());
        }
    }
}

/// Read-only import across all 5 harnesses with deduplication & plaintext secret sanitization (I1-15, I1-16).
pub fn import_local_manifest(home: &Path) -> EnvManifest {
    let mut manifest = EnvManifest::default();

    import_json_mcp_file(&mut manifest, &home.join(".claude.json"), "claude");
    import_json_mcp_file(&mut manifest, &home.join(".gemini/config/mcp_config.json"), "antigravity");
    import_json_mcp_file(&mut manifest, &home.join(".omp/agent/mcp.json"), "omp");

    // Import MCP from ~/.codex/config.toml
    if let Ok(raw) = fs::read_to_string(home.join(".codex/config.toml")) {
        if let Ok(parsed) = toml::from_str::<toml::Value>(&raw) {
            if let Some(toml::Value::Table(servers)) = parsed.get("mcp_servers") {
                for (name, v) in servers {
                    let entry = manifest
                        .mcp_servers
                        .entry(name.clone())
                        .or_insert_with(|| McpServerSpec {
                            enabled: true,
                            transport: None,
                            command: v.get("command").and_then(|x| x.as_str()).map(String::from),
                            args: v
                                .get("args")
                                .and_then(|x| x.as_array())
                                .map(|arr| arr.iter().filter_map(|s| s.as_str().map(String::from)).collect())
                                .unwrap_or_default(),
                            cwd: v.get("cwd").and_then(|x| x.as_str()).map(String::from),
                            url: v.get("url").and_then(|x| x.as_str()).map(String::from),
                            headers: BTreeMap::new(),
                            timeout_secs: v.get("startup_timeout_sec").and_then(|x| x.as_integer()).map(|n| n as u64),
                            env: BTreeMap::new(),
                            env_vars: v
                                .get("env_vars")
                                .and_then(|x| x.as_array())
                                .map(|arr| arr.iter().filter_map(|s| s.as_str().map(String::from)).collect())
                                .unwrap_or_default(),
                            enabled_tools: v
                                .get("enabled_tools")
                                .and_then(|x| x.as_array())
                                .map(|arr| arr.iter().filter_map(|s| s.as_str().map(String::from)).collect())
                                .unwrap_or_default(),
                            disabled_tools: v
                                .get("disabled_tools")
                                .and_then(|x| x.as_array())
                                .map(|arr| arr.iter().filter_map(|s| s.as_str().map(String::from)).collect())
                                .unwrap_or_default(),
                            harnesses: vec![],
                        });
                    if !entry.harnesses.contains(&"codex".to_string()) {
                        entry.harnesses.push("codex".into());
                    }
                }
            }
        }
    }

    // Import Codex AGENTS.md
    if let Ok(md) = fs::read_to_string(home.join(".codex/AGENTS.md")) {
        if !md.trim().is_empty() {
            manifest.rules.insert(
                "codex-global".into(),
                RuleSpec {
                    content: md,
                    harnesses: vec!["codex".into()],
                },
            );
        }
    }

    // Import hooks from claude, codex, antigravity
    for (key, harness, rel) in [
        ("claude-settings", "claude", ".claude/settings.json"),
        ("codex-hooks", "codex", ".codex/hooks.json"),
        ("antigravity-hooks", "antigravity", ".gemini/config/hooks.json"),
    ] {
        if let Ok(raw) = fs::read_to_string(home.join(rel)) {
            if serde_json::from_str::<Value>(&raw).is_ok() {
                manifest.hooks.insert(
                    key.into(),
                    HookSpec {
                        harness: harness.into(),
                        target_rel: rel.into(),
                        raw_json: raw,
                    },
                );
            }
        }
    }

    manifest
}

fn expand_home(home: &Path, raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(raw)
    }
}

fn is_unpinned_runner(spec: &McpServerSpec) -> Option<String> {
    let cmd = spec.command.as_deref().unwrap_or("");
    if cmd == "npx" || cmd.ends_with("/npx") {
        let pkg = spec.args.iter().find(|a| !a.starts_with('-'));
        if let Some(p) = pkg {
            let has_version = p.rfind('@').map(|i| i > 0).unwrap_or(false) && !p.ends_with("@latest");
            if !has_version {
                return Some(format!("Unpinned npx package `{}` (supply-chain drift risk; pin exact @x.y.z)", p));
            }
        }
    }
    if cmd == "uvx" || cmd.ends_with("/uvx") {
        let pkg = spec.args.iter().find(|a| !a.starts_with('-'));
        if let Some(p) = pkg {
            if !p.contains("==") && !p.contains('@') {
                return Some(format!("Unpinned uvx package `{}` (pin exact version)", p));
            }
        }
    }
    None
}

/// Environment Audit & Startup Context Budget Estimator
pub fn run_audit(home: &Path, manifest: &EnvManifest) -> AuditReport {
    let mut findings = Vec::new();

    // 0. Manifest validation issues (secrets, foreign vars, schema errors)
    let val = manifest.validate();
    for iss in val.issues {
        findings.push(AuditFinding {
            severity: if iss.is_error { Severity::Error } else { Severity::Warn },
            category: iss.code,
            harness: "manifest".into(),
            path: None,
            message: format!("{}: {}", iss.path, iss.message),
        });
    }

    // I1-01: Silently ignored shadow config detection (~/.claude/mcp.json)
    let shadow_claude_mcp = home.join(".claude/mcp.json");
    if shadow_claude_mcp.exists() {
        findings.push(AuditFinding {
            severity: Severity::Warn,
            category: "shadow_config".into(),
            harness: "claude".into(),
            path: Some(shadow_claude_mcp),
            message: "~/.claude/mcp.json exists but is silently ignored by Claude Code CLI (which reads ~/.claude.json)".into(),
        });
    }

    // I1-04: Unpinned npx/uvx runners
    for (name, spec) in &manifest.mcp_servers {
        if spec.enabled {
            if let Some(msg) = is_unpinned_runner(spec) {
                findings.push(AuditFinding {
                    severity: Severity::Warn,
                    category: "unpinned_runner".into(),
                    harness: "manifest".into(),
                    path: None,
                    message: format!("mcp_servers.{}: {}", name, msg),
                });
            }
        }
    }

    // I1-17: Malformed JSON/TOML + backup clutter audit across harnesses
    for (harness, rel, is_toml) in [
        ("claude", ".claude.json", false),
        ("claude", ".claude/settings.json", false),
        ("codex", ".codex/config.toml", true),
        ("antigravity", ".gemini/config/mcp_config.json", false),
        ("pi", ".pi/agent/settings.json", false),
        ("omp", ".omp/agent/mcp.json", false),
    ] {
        let p = home.join(rel);
        if p.exists() {
            if let Ok(raw) = fs::read_to_string(&p) {
                let ok = if is_toml {
                    toml::from_str::<toml::Value>(&raw).is_ok()
                } else {
                    serde_json::from_str::<Value>(&raw).is_ok()
                };
                if !ok {
                    findings.push(AuditFinding {
                        severity: Severity::Error,
                        category: "malformed_config".into(),
                        harness: harness.into(),
                        path: Some(p),
                        message: "Live config file is syntactically malformed (Plinth refuses destructive overwrite)".into(),
                    });
                }
            }
        }
    }
    for (harness, dir_rel) in [
        ("claude", ".claude"),
        ("codex", ".codex"),
        ("omp", ".omp/agent"),
    ] {
        let dir = home.join(dir_rel);
        if let Ok(rd) = fs::read_dir(&dir) {
            let bak_count = rd
                .flatten()
                .filter(|e| {
                    let n = e.file_name().to_string_lossy().to_string();
                    n.contains(".bak") || n.starts_with(".forge-backup-")
                })
                .count();
            if bak_count >= 10 {
                findings.push(AuditFinding {
                    severity: Severity::Info,
                    category: "backup_clutter".into(),
                    harness: harness.into(),
                    path: Some(dir),
                    message: format!("{} legacy backup files/dirs detected in {}", bak_count, dir_rel),
                });
            }
        }
    }

    // I5-19: Static MCP binary / cwd / missing env checks
    let mcp_health = check_mcp_health(manifest, false, 1500);
    for s in &mcp_health.servers {
        if s.status == HealthStatus::Unhealthy || s.status == HealthStatus::Degraded {
            for iss in &s.issues {
                findings.push(AuditFinding {
                    severity: if s.status == HealthStatus::Unhealthy { Severity::Error } else { Severity::Warn },
                    category: "mcp_health".into(),
                    harness: "mcp".into(),
                    path: s.resolved_binary.clone(),
                    message: format!("mcp_servers.{}: {}", s.name, iss),
                });
            }
        }
    }

    // I8-17: Warn if home/target paths are on WSL2 /mnt/ (9p mount drops inotify events)
    if home.to_string_lossy().starts_with("/mnt/") && manifest.drift.reconcile_interval_secs.is_none() {
        findings.push(AuditFinding {
            severity: Severity::Warn,
            category: "wsl2_mnt_inotify".into(),
            harness: "guard".into(),
            path: Some(home.to_path_buf()),
            message: "Home path is on /mnt/ (WSL2 9p mount drops inotify events); set `drift.reconcile_interval_secs = 5`".into(),
        });
    }

    // 1. Check magpie library overlap
    let magpie = inspect_magpie(home);
    for w in magpie.library_overlap_warnings {
        findings.push(AuditFinding {
            severity: Severity::Warn,
            category: "magpie_coexistence".into(),
            harness: "magpie".into(),
            path: Some(home.join(".config/magpie/library.json")),
            message: w,
        });
    }

    // 2. Scan shared skills directory (I2-01..I2-09, I2-18)
    let skills_dir = expand_home(home, &manifest.skills.store_dir);
    if let Ok(rd) = fs::read_dir(&skills_dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_symlink() && !p.exists() {
                findings.push(AuditFinding {
                    severity: Severity::Warn,
                    category: "broken_symlink".into(),
                    harness: "shared".into(),
                    path: Some(p),
                    message: "Broken symlink in skills store directory".into(),
                });
            }
        }
    }
    let skills_rep = scan_skills(home, manifest);
    for sk in &skills_rep.skills {
        for w in &sk.warnings {
            findings.push(AuditFinding {
                severity: Severity::Warn,
                category: "skill_lint".into(),
                harness: "skills".into(),
                path: Some(sk.path.clone()),
                message: format!("{}: {}", sk.name, w),
            });
        }
        for sf in &sk.security_flags {
            findings.push(AuditFinding {
                severity: Severity::Error,
                category: "skill_security".into(),
                harness: "skills".into(),
                path: Some(sk.path.clone()),
                message: format!("{}: {}", sk.name, sf),
            });
        }
    }
    for dup in &skills_rep.duplicates {
        findings.push(AuditFinding {
            severity: Severity::Warn,
            category: "skill_duplicate".into(),
            harness: "skills".into(),
            path: dup.locations.first().cloned(),
            message: format!(
                "Duplicate skill `{}` found in {} distinct locations",
                dup.skill_name,
                dup.locations.len()
            ),
        });
    }
    for ov in &skills_rep.overlaps {
        findings.push(AuditFinding {
            severity: Severity::Warn,
            category: "skill_overlap".into(),
            harness: "skills".into(),
            path: None,
            message: format!(
                "Overlapping descriptions between `{}` and `{}` (Jaccard={:.2})",
                ov.skill_a, ov.skill_b, ov.similarity
            ),
        });
    }
    let total_skills = skills_rep.total_enabled;
    let skill_frontmatter_tokens = skills_rep.total_frontmatter_tokens;

    // 3. Static Hook & Guardrail Linter (I3-11..I3-17)
    let hooks_rep = lint_hooks(home, manifest);
    findings.extend(hooks_rep.findings);

    // 4. Context token budget estimation (exact frontmatter tokens + MCP tool ceiling check I2-09, I2-12, I2-13)
    let harnesses = ["claude", "codex", "antigravity", "pi", "omp"];
    let mut per_harness = Vec::new();
    let resolved = manifest.resolved(None);
    for h in harnesses {
        let enabled_for_h: Vec<(&String, &McpServerSpec)> = resolved
            .mcp_servers
            .iter()
            .filter(|(_, s)| s.enabled && s.harnesses.iter().any(|x| x == h || x == "*"))
            .collect();
        let mcp_count = enabled_for_h.len();
        let (est_tools, mcp_tokens) = if resolved.gateway.enabled && mcp_count > 0 {
            let hotbar_stdio_tools: usize = enabled_for_h
                .iter()
                .filter(|(name, spec)| {
                    *name != "plinth"
                        && spec.inferred_transport() == McpTransport::Stdio
                        && resolved.gateway.hotbar.iter().any(|hb| hb == *name)
                })
                .map(|(_, spec)| {
                    if !spec.enabled_tools.is_empty() {
                        spec.enabled_tools.len()
                    } else {
                        12
                    }
                })
                .sum();
            let total_gw_tools = 20 + hotbar_stdio_tools;
            let gw_tokens = 2000 + (hotbar_stdio_tools * 65);
            (total_gw_tools, gw_tokens)
        } else {
            let direct_tools: usize = enabled_for_h
                .iter()
                .map(|(_, spec)| {
                    if !spec.enabled_tools.is_empty() {
                        spec.enabled_tools.len()
                    } else {
                        12
                    }
                })
                .sum();
            (direct_tools, mcp_count * 350)
        };
        if est_tools >= resolved.max_mcp_tools_warn {
            findings.push(AuditFinding {
                severity: Severity::Warn,
                category: "mcp_tool_ceiling".into(),
                harness: h.into(),
                path: None,
                message: format!(
                    "Estimated ~{} MCP tools ({} servers) approaches client 128-tool degradation ceiling",
                    est_tools, mcp_count
                ),
            });
        }
        let rules_bytes: usize = resolved
            .rules
            .values()
            .filter(|r| r.harnesses.iter().any(|x| x == h || x == "*"))
            .map(|r| r.content.len())
            .sum();
        let est_tokens = (rules_bytes / 4) + mcp_tokens + skill_frontmatter_tokens;
        if est_tokens > resolved.max_startup_tokens {
            findings.push(AuditFinding {
                severity: Severity::Warn,
                category: "context_budget".into(),
                harness: h.into(),
                path: None,
                message: format!(
                    "Startup context budget (~{} tokens) exceeds cap ({} tokens): {} MCPs, {} enabled skills",
                    est_tokens, resolved.max_startup_tokens, mcp_count, total_skills
                ),
            });
        }
        per_harness.push(HarnessBudget {
            harness: h.into(),
            mcp_count,
            rules_bytes,
            skills_count: total_skills,
            estimated_tokens: est_tokens,
        });
    }

    AuditReport {
        findings,
        budget: ContextBudgetReport {
            per_harness,
            total_skills_installed: total_skills,
        },
    }
}
