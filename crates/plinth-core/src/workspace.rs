use crate::manifest::{EnvManifest, McpServerSpec, RuleSpec};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

fn default_true() -> bool {
    true
}

/// Project-local `.plinth.toml` overlay supporting `inherit = false` isolation (I4-06..I4-10).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceOverlay {
    #[serde(default = "default_true")]
    pub inherit: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(default)]
    pub mcp_servers: BTreeMap<String, McpServerSpec>,
    #[serde(default)]
    pub rules: BTreeMap<String, RuleSpec>,
}

impl WorkspaceOverlay {
    pub fn load(path: &Path) -> Result<Self> {
        let raw = fs::read_to_string(path)
            .with_context(|| format!("failed reading workspace overlay {}", path.display()))?;
        let ov: Self = toml::from_str(&raw)
            .with_context(|| format!("failed parsing workspace overlay {}", path.display()))?;
        Ok(ov)
    }
}

/// Discover nearest `.plinth.toml` walking upward from `start_dir`, stopping at git root or `home` (I4-07).
pub fn discover_workspace_overlay(start_dir: &Path, home: &Path) -> Option<PathBuf> {
    let mut cur = start_dir.to_path_buf();
    loop {
        let candidate = cur.join(".plinth.toml");
        if candidate.is_file() {
            return Some(candidate);
        }
        let legacy_candidate = cur.join(".substrate.toml");
        if legacy_candidate.is_file() {
            return Some(legacy_candidate);
        }
        if cur == home || cur.join(".git").exists() {
            return None;
        }
        if !cur.pop() {
            return None;
        }
    }
}

/// Detect whether `dir` is a Git worktree (`.git` is a regular file pointing to `gitdir: ...`) (I4-11).
pub fn is_git_worktree(dir: &Path) -> bool {
    let git_path = dir.join(".git");
    git_path.is_file()
}

/// Merge global manifest with project-local `.plinth.toml` overlay (I4-08, I4-10).
/// - When `inherit == false`: discards inherited global MCP servers (zero monorepo leakage!).
/// - When `inherit == true`: keeps global governance rules & profile MCPs, merging local additions/overrides on top.
pub fn merge_workspace_overlay(global: &EnvManifest, overlay: &WorkspaceOverlay) -> EnvManifest {
    let mut merged = global.resolved(overlay.profile.as_deref());
    if !overlay.inherit {
        merged.mcp_servers.clear();
        merged.rules.clear();
    }
    for (k, v) in &overlay.mcp_servers {
        merged.mcp_servers.insert(k.clone(), v.clone());
    }
    for (k, v) in &overlay.rules {
        merged.rules.insert(k.clone(), v.clone());
    }
    merged
}
