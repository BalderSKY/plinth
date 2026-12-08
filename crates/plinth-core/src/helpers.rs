use anyhow::{anyhow, Context, Result};
use std::path::{Path, PathBuf};

use crate::EnvManifest;

/// Expand a leading `~` or `~/` against the provided `home` directory.
pub fn expand_home(raw: &str, home: &Path) -> PathBuf {
    if raw == "~" {
        return home.to_path_buf();
    }
    if let Some(rest) = raw.strip_prefix("~/") {
        return home.join(rest);
    }
    PathBuf::from(raw)
}

/// Atomically write bytes to `path` via a sibling temporary file and rename.
pub fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create directory {}", parent.display()))?;
    }
    let tmp = path.with_extension(format!(
        "tmp.{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    std::fs::write(&tmp, bytes)
        .with_context(|| format!("failed to write temp file {}", tmp.display()))?;
    std::fs::rename(&tmp, path)
        .with_context(|| format!("failed to rename {} to {}", tmp.display(), path.display()))?;
    Ok(())
}

/// Validate a manifest and fail with a formatted message if any blocking errors exist.
pub fn validate_blocking_manifest(manifest: &EnvManifest) -> Result<()> {
    let report = manifest.validate();
    if report.valid {
        return Ok(());
    }
    let msgs: Vec<String> = report
        .issues
        .into_iter()
        .filter(|i| i.is_error)
        .map(|i| format!("{}: {}", i.path, i.message))
        .collect();
    Err(anyhow!("manifest validation failed: {}", msgs.join("; ")))
}

/// Ensure an MCP server is included in the active profile's allowlist/delta rules.
pub fn ensure_mcp_in_active_profile(manifest: &mut EnvManifest, name: &str) {
    let active = manifest.active_profile.clone();
    if let Some(profile) = manifest.profiles.get_mut(&active) {
        profile.mcp_remove.retain(|item| item != name);
        if let Some(list) = profile.mcp_servers.as_mut() {
            if !list.iter().any(|item| item == name) {
                list.push(name.to_string());
            }
        }
    }
}

/// Toggle a skill's enabled/disabled state consistently in `manifest.skills` and active profile.
pub fn set_skill_enabled_in_manifest(manifest: &mut EnvManifest, name: &str, enabled: bool) {
    let active = manifest.active_profile.clone();
    if enabled {
        manifest.skills.disabled.retain(|s| s != name);
        if !manifest.skills.enabled.iter().any(|s| s == "*" || s == name) {
            manifest.skills.enabled.push(name.to_string());
        }
        if let Some(profile) = manifest.profiles.get_mut(&active) {
            if let Some(disabled) = profile.skills_disabled.as_mut() {
                disabled.retain(|s| s != name);
            }
            if let Some(en) = profile.skills_enabled.as_mut() {
                if !en.iter().any(|s| s == "*" || s == name) {
                    en.push(name.to_string());
                }
            }
        }
    } else {
        if !manifest.skills.disabled.iter().any(|s| s == name) {
            manifest.skills.disabled.push(name.to_string());
        }
        manifest.skills.enabled.retain(|s| s != name);
        if let Some(profile) = manifest.profiles.get_mut(&active) {
            if let Some(en) = profile.skills_enabled.as_mut() {
                en.retain(|s| s != name);
            }
            if let Some(disabled) = profile.skills_disabled.as_mut() {
                if !disabled.iter().any(|s| s == name) {
                    disabled.push(name.to_string());
                }
            }
        }
    }
}
