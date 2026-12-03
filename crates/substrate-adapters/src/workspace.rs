use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::fs;
use std::path::{Path, PathBuf};
use substrate_core::{
    discover_workspace_overlay, is_git_worktree, merge_workspace_overlay, resolve_env_refs,
    EnvManifest, McpTransport, WorkspaceOverlay,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceApplyReport {
    pub workspace_dir: PathBuf,
    pub overlay_path: Option<PathBuf>,
    pub is_worktree: bool,
    pub written_files: Vec<PathBuf>,
}

/// Export standalone `--mcp-config` JSON for Claude Code shell wrappers (I4-16).
pub fn export_claude_mcp_json(manifest: &EnvManifest, profile: Option<&str>) -> Value {
    let resolved = manifest.resolved(profile);
    let mut servers = Map::new();
    for (name, spec) in &resolved.mcp_servers {
        if !spec.enabled {
            continue;
        }
        if !spec.harnesses.iter().any(|h| h == "claude" || h == "*") {
            continue;
        }
        let mut obj = Map::new();
        if let Some(url) = &spec.url {
            let (ru, _) = resolve_env_refs(url);
            let t = match spec.inferred_transport() {
                McpTransport::Sse => "sse",
                _ => "http",
            };
            obj.insert("type".into(), Value::String(t.into()));
            obj.insert("url".into(), Value::String(ru));
        } else if let Some(cmd) = &spec.command {
            obj.insert("type".into(), Value::String("stdio".into()));
            obj.insert("command".into(), Value::String(cmd.clone()));
            if !spec.args.is_empty() {
                obj.insert(
                    "args".into(),
                    Value::Array(spec.args.iter().map(|a| Value::String(a.clone())).collect()),
                );
            }
        }
        if !spec.headers.is_empty() {
            let mut hm = Map::new();
            for (k, v) in &spec.headers {
                let (rv, _) = resolve_env_refs(v);
                hm.insert(k.clone(), Value::String(rv));
            }
            obj.insert("headers".into(), Value::Object(hm));
        }
        if !spec.env.is_empty() {
            let mut em = Map::new();
            for (k, v) in &spec.env {
                let (rv, _) = resolve_env_refs(v);
                em.insert(k.clone(), Value::String(rv));
            }
            obj.insert("env".into(), Value::Object(em));
        }
        servers.insert(name.clone(), Value::Object(obj));
    }
    let mut root = Map::new();
    root.insert("mcpServers".into(), Value::Object(servers));
    Value::Object(root)
}

/// Compile workspace-scoped `.mcp.json`, `AGENTS.md`, and `CLAUDE.md` from single source of truth (I4-09, I4-11).
pub fn project_workspace_files(
    home: &Path,
    workspace_dir: &Path,
    global_manifest: &EnvManifest,
) -> Result<WorkspaceApplyReport> {
    let overlay_path = discover_workspace_overlay(workspace_dir, home);
    let effective = if let Some(ov_p) = &overlay_path {
        let ov = WorkspaceOverlay::load(ov_p)?;
        merge_workspace_overlay(global_manifest, &ov)
    } else {
        let auto_prof = global_manifest.resolve_profile_for_dir(home, workspace_dir, None);
        global_manifest.resolved(Some(&auto_prof))
    };

    let mut written = Vec::new();

    // 1. Write .mcp.json
    let mcp_json = export_claude_mcp_json(&effective, None);
    let mcp_path = workspace_dir.join(".mcp.json");
    fs::write(&mcp_path, format!("{}\n", serde_json::to_string_pretty(&mcp_json)?))?;
    written.push(mcp_path);

    // 2. Compile unified rules into both AGENTS.md and CLAUDE.md (zero multi-harness drift)
    if !effective.rules.is_empty() {
        let mut parts = Vec::new();
        for (name, r) in &effective.rules {
            parts.push(format!("<!-- substrate:rule:{} -->\n{}", name, r.content.trim_end()));
        }
        let body = format!("{}\n", parts.join("\n\n"));
        for fname in ["AGENTS.md", "CLAUDE.md"] {
            let p = workspace_dir.join(fname);
            fs::write(&p, &body)?;
            written.push(p);
        }
    }

    Ok(WorkspaceApplyReport {
        workspace_dir: workspace_dir.to_path_buf(),
        overlay_path,
        is_worktree: is_git_worktree(workspace_dir),
        written_files: written,
    })
}
