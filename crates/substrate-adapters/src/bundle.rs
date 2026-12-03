use crate::skills::scan_skills;
use anyhow::{anyhow, Result};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use substrate_core::{
    detect_plaintext_secret, extract_env_refs, CasStore, EnvManifest,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PortableBundle {
    pub format_version: u32,
    pub exported_at: String,
    pub source_os: String,
    pub source_host: String,
    pub required_env_vars: Vec<String>,
    pub skill_hashes: BTreeMap<String, String>,
    pub manifest: EnvManifest,
    pub bundle_sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubstrateLockfile {
    pub lock_version: u32,
    pub generated_at: String,
    pub manifest_sha256: String,
    pub mcp_hashes: BTreeMap<String, String>,
    pub rule_hashes: BTreeMap<String, String>,
    pub hook_hashes: BTreeMap<String, String>,
    pub skill_hashes: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LockVerifyReport {
    pub matches: bool,
    pub diffs: Vec<String>,
}

fn rewrite_home_to_placeholder(s: &str, home_str: &str) -> String {
    if home_str.is_empty() || home_str == "/" {
        return s.to_string();
    }
    s.replace(home_str, "${HOME}")
}

fn expand_placeholder_to_home(s: &str, home_str: &str) -> String {
    s.replace("${HOME}", home_str)
}

fn sanitize_string_map(
    map: &mut BTreeMap<String, String>,
    req_vars: &mut BTreeSet<String>,
    home_str: &str,
) {
    for (k, v) in map.iter_mut() {
        *v = rewrite_home_to_placeholder(v, home_str);
        if detect_plaintext_secret(v).is_some() {
            let var_name = k
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() {
                        c.to_ascii_uppercase()
                    } else {
                        '_'
                    }
                })
                .collect::<String>();
            *v = format!("${{env:{}}}", var_name);
            req_vars.insert(var_name);
        } else {
            for r in extract_env_refs(v) {
                req_vars.insert(r);
            }
        }
    }
}

fn compute_bundle_checksum(manifest: &EnvManifest, skill_hashes: &BTreeMap<String, String>) -> String {
    let payload = serde_json::json!({
        "manifest": manifest,
        "skill_hashes": skill_hashes,
    });
    CasStore::sha256_bytes(serde_json::to_string(&payload).unwrap_or_default().as_bytes())
}

/// Export a cross-machine portable, zero-secret bundle with `${HOME}` normalization (I6-01..I6-07, I6-13).
pub fn export_portable_bundle(home: &Path, manifest: &EnvManifest) -> PortableBundle {
    let home_str = home.to_string_lossy().to_string();
    let mut sanitized = manifest.clone();
    let mut req_vars = BTreeSet::new();

    for spec in sanitized.mcp_servers.values_mut() {
        if let Some(cmd) = &mut spec.command {
            *cmd = rewrite_home_to_placeholder(cmd, &home_str);
        }
        for a in &mut spec.args {
            *a = rewrite_home_to_placeholder(a, &home_str);
        }
        if let Some(cwd) = &mut spec.cwd {
            *cwd = rewrite_home_to_placeholder(cwd, &home_str);
        }
        if let Some(u) = &mut spec.url {
            for r in extract_env_refs(u) {
                req_vars.insert(r);
            }
        }
        for ev in &spec.env_vars {
            req_vars.insert(ev.clone());
        }
        sanitize_string_map(&mut spec.env, &mut req_vars, &home_str);
        sanitize_string_map(&mut spec.headers, &mut req_vars, &home_str);
    }

    sanitized.skills.store_dir = rewrite_home_to_placeholder(&sanitized.skills.store_dir, &home_str);
    for ws in sanitized.workspaces.values_mut() {
        ws.path_prefix = rewrite_home_to_placeholder(&ws.path_prefix, &home_str);
    }

    let skills_rep = scan_skills(home, manifest);
    let mut skill_hashes = BTreeMap::new();
    for s in skills_rep.skills {
        if s.enabled {
            skill_hashes.insert(s.name, s.sha256);
        }
    }

    let checksum = compute_bundle_checksum(&sanitized, &skill_hashes);
    let host = std::env::var("HOSTNAME")
        .or_else(|_| std::fs::read_to_string("/etc/hostname").map(|s| s.trim().to_string()))
        .unwrap_or_else(|_| "unknown".into());

    PortableBundle {
        format_version: 1,
        exported_at: Utc::now().to_rfc3339(),
        source_os: std::env::consts::OS.into(),
        source_host: host,
        required_env_vars: req_vars.into_iter().collect(),
        skill_hashes,
        manifest: sanitized,
        bundle_sha256: checksum,
    }
}

/// Import a portable bundle into target `$HOME`, verifying checksum & expanding `${HOME}` (I6-03, I6-07..I6-09, I6-12).
/// Returns `(resulting_manifest, cross_os_warnings)`.
pub fn import_portable_bundle(
    home: &Path,
    bundle: &PortableBundle,
    existing: Option<&EnvManifest>,
    merge: bool,
) -> Result<(EnvManifest, Vec<String>)> {
    let expected = compute_bundle_checksum(&bundle.manifest, &bundle.skill_hashes);
    if expected != bundle.bundle_sha256 {
        return Err(anyhow!(
            "bundle checksum mismatch: expected {}, got {}",
            bundle.bundle_sha256,
            expected
        ));
    }

    let home_str = home.to_string_lossy().to_string();
    let mut incoming = bundle.manifest.clone();
    let mut warnings = Vec::new();

    for (name, spec) in &mut incoming.mcp_servers {
        if let Some(cmd) = &mut spec.command {
            *cmd = expand_placeholder_to_home(cmd, &home_str);
            if cfg!(target_os = "linux") && cmd.starts_with("/Users/") {
                warnings.push(format!("mcp_servers.{}: macOS path `{}` detected on Linux", name, cmd));
            }
        }
        for a in &mut spec.args {
            *a = expand_placeholder_to_home(a, &home_str);
        }
        if let Some(cwd) = &mut spec.cwd {
            *cwd = expand_placeholder_to_home(cwd, &home_str);
        }
        for v in spec.env.values_mut() {
            *v = expand_placeholder_to_home(v, &home_str);
        }
        for v in spec.headers.values_mut() {
            *v = expand_placeholder_to_home(v, &home_str);
        }
    }
    incoming.skills.store_dir = expand_placeholder_to_home(&incoming.skills.store_dir, &home_str);
    for ws in incoming.workspaces.values_mut() {
        ws.path_prefix = expand_placeholder_to_home(&ws.path_prefix, &home_str);
    }

    if merge {
        if let Some(cur) = existing {
            let mut merged = cur.clone();
            for (k, v) in incoming.mcp_servers {
                merged.mcp_servers.insert(k, v);
            }
            for (k, v) in incoming.rules {
                merged.rules.insert(k, v);
            }
            for (k, v) in incoming.hooks {
                merged.hooks.insert(k, v);
            }
            for (k, v) in incoming.profiles {
                merged.profiles.insert(k, v);
            }
            for (k, v) in incoming.workspaces {
                merged.workspaces.insert(k, v);
            }
            return Ok((merged, warnings));
        }
    }

    Ok((incoming, warnings))
}

/// Generate deterministic `SubstrateLockfile` pinning SHA-256 of every primitive & skill (I6-10).
pub fn generate_lockfile(home: &Path, manifest: &EnvManifest) -> SubstrateLockfile {
    let mut mcp_hashes = BTreeMap::new();
    for (k, v) in &manifest.mcp_servers {
        mcp_hashes.insert(
            k.clone(),
            CasStore::sha256_bytes(serde_json::to_string(v).unwrap_or_default().as_bytes()),
        );
    }
    let mut rule_hashes = BTreeMap::new();
    for (k, v) in &manifest.rules {
        rule_hashes.insert(k.clone(), CasStore::sha256_bytes(v.content.as_bytes()));
    }
    let mut hook_hashes = BTreeMap::new();
    for (k, v) in &manifest.hooks {
        hook_hashes.insert(k.clone(), CasStore::sha256_bytes(v.raw_json.as_bytes()));
    }
    let mut skill_hashes = BTreeMap::new();
    for s in scan_skills(home, manifest).skills {
        if s.enabled {
            skill_hashes.insert(s.name, s.sha256);
        }
    }

    SubstrateLockfile {
        lock_version: 1,
        generated_at: Utc::now().to_rfc3339(),
        manifest_sha256: manifest.sha256(),
        mcp_hashes,
        rule_hashes,
        hook_hashes,
        skill_hashes,
    }
}

/// Verify live environment against a pinned `SubstrateLockfile` (I6-11).
pub fn verify_lockfile(home: &Path, manifest: &EnvManifest, lock: &SubstrateLockfile) -> LockVerifyReport {
    let cur = generate_lockfile(home, manifest);
    let mut diffs = Vec::new();

    for (label, expected, actual) in [
        ("mcp", &lock.mcp_hashes, &cur.mcp_hashes),
        ("rule", &lock.rule_hashes, &cur.rule_hashes),
        ("hook", &lock.hook_hashes, &cur.hook_hashes),
        ("skill", &lock.skill_hashes, &cur.skill_hashes),
    ] {
        for (k, h) in expected {
            match actual.get(k) {
                None => diffs.push(format!("REMOVED {}:{}", label, k)),
                Some(ah) if ah != h => diffs.push(format!("MODIFIED {}:{}", label, k)),
                _ => {}
            }
        }
        for k in actual.keys() {
            if !expected.contains_key(k) {
                diffs.push(format!("ADDED {}:{}", label, k));
            }
        }
    }

    LockVerifyReport {
        matches: diffs.is_empty(),
        diffs,
    }
}

/// Render `.env.example` from bundle required env vars (I6-14).
pub fn render_env_template(bundle: &PortableBundle) -> String {
    let mut out = String::from("# Generated by Substrate — fill values locally, never commit real secrets\n");
    for var in &bundle.required_env_vars {
        out.push_str(&format!("{}=\n", var));
    }
    out
}

/// Render AI-config CODEOWNERS snippet (I6-15).
pub fn render_codeowners(owner: &str) -> String {
    format!(
        "# AI Agent Environment Governance (generated by Substrate)\n\
         .mcp.json {}\n\
         .substrate.toml {}\n\
         substrate.lock.toml {}\n\
         CLAUDE.md {}\n\
         AGENTS.md {}\n\
         .claude/ {}\n\
         .codex/ {}\n",
        owner, owner, owner, owner, owner, owner, owner
    )
}
