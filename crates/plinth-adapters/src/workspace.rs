use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use plinth_core::{
    discover_workspace_overlay, expand_home, is_git_worktree, merge_workspace_overlay,
    resolve_env_refs, EnvManifest, McpTransport, WorkspaceOverlay, WorkspaceRule,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceApplyReport {
    pub workspace_dir: PathBuf,
    pub overlay_path: Option<PathBuf>,
    pub is_worktree: bool,
    pub written_files: Vec<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceGitInfo {
    pub is_git_repo: bool,
    pub is_worktree: bool,
    pub branch: Option<String>,
    pub dirty_count: usize,
    pub remote_url: Option<String>,
    pub remote_repo: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceMattInfo {
    pub configured: bool,
    pub detected_tracker: String, // "github" | "gitlab" | "local"
    pub is_monorepo: bool,
    pub issue_tracker_md: bool,
    pub triage_labels_md: bool,
    pub domain_md: bool,
    pub adr_dir: bool,
    pub has_agent_skills_block: bool,
    pub has_verify_skill: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PstackGlobalStatus {
    pub agents_file: bool,
    pub claude_file: bool,
    pub cursor_file: bool,
    pub synced: bool,
    pub budget: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceAociInfo {
    pub binary_available: bool,
    pub initialized: bool,
    pub state: String, // "uninitialized" | "skeleton" | "aligned" | "drift" | "unavailable"
    pub indexed_entries: usize,
    pub baseline_files: usize,
    pub missing_entries: usize,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceDocsInfo {
    pub agents_md: bool,
    pub claude_md: bool,
    pub context_md: bool,
    pub coding_standards_md: bool,
    pub agents_has_aoci_block: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceMcpInfo {
    pub has_mcp_json: bool,
    pub has_codex_toml: bool,
    pub servers: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceHooksInfo {
    pub has_pre_commit: bool,
    pub hooks_path_active: bool,
    pub configured_hooks_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceOverlayInfo {
    pub has_plinth_toml: bool,
    pub path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceDesiredGovernance {
    pub aoci: bool,
    pub hooks: bool,
    pub project_mcp: bool,
    pub docs_scaffold: bool,
    #[serde(default)]
    pub matt: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceInspection {
    pub id: String,
    pub name: String,
    pub path: String,
    pub exists: bool,
    pub registered: bool,
    pub profile: String,
    pub git: WorkspaceGitInfo,
    pub matt: WorkspaceMattInfo,
    pub aoci: WorkspaceAociInfo,
    pub docs: WorkspaceDocsInfo,
    pub project_mcp: WorkspaceMcpInfo,
    pub hooks: WorkspaceHooksInfo,
    pub overlay: WorkspaceOverlayInfo,
    pub desired: WorkspaceDesiredGovernance,
    pub health: String, // "healthy" | "partial" | "uninitialized"
    pub missing_items: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WorkspaceBootstrapOpts {
    #[serde(default)]
    pub docs_scaffold: Option<bool>,
    #[serde(default)]
    pub hooks: Option<bool>,
    #[serde(default)]
    pub project_mcp: Option<bool>,
    #[serde(default)]
    pub aoci: Option<bool>,
    #[serde(default)]
    pub matt_skills: Option<bool>,
    #[serde(default)]
    pub matt_tracker: Option<String>, // "auto" | "github" | "gitlab" | "local"
    #[serde(default)]
    pub matt_include_triage: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceBootstrapReport {
    pub workspace_id: String,
    pub path: String,
    pub actions_taken: Vec<String>,
    pub skipped: Vec<String>,
    pub warnings: Vec<String>,
    pub inspection: WorkspaceInspection,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceAociActionReport {
    pub workspace_id: String,
    pub action: String,
    pub ok: bool,
    pub output: String,
    pub inspection: WorkspaceInspection,
}

pub fn find_aoci_binary(home: &Path) -> Option<PathBuf> {
    let local_bin = home.join(".local/bin/aoci");
    if local_bin.is_file() {
        return Some(local_bin);
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for seg in path_var.split(':') {
            let cand = Path::new(seg).join("aoci");
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

pub fn slugify_workspace_id(dir: &Path) -> String {
    let base = dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("workspace");
    let mut slug: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    slug = slug.trim_matches('-').to_string();
    if slug.is_empty() {
        "workspace".to_string()
    } else {
        slug
    }
}

fn parse_remote_slug(url: &str) -> Option<String> {
    let trimmed = url.trim().trim_end_matches(".git").trim_end_matches('/');
    if let Some((_, rest)) = trimmed.split_once("github.com:") {
        return Some(rest.to_string());
    }
    if let Some((_, rest)) = trimmed.split_once("github.com/") {
        return Some(rest.to_string());
    }
    if let Some((_, rest)) = trimmed.split_once("gitlab.com:") {
        return Some(rest.to_string());
    }
    if let Some((_, rest)) = trimmed.split_once("gitlab.com/") {
        return Some(rest.to_string());
    }
    None
}

fn inspect_git(dir: &Path) -> WorkspaceGitInfo {
    let git_entry = dir.join(".git");
    let is_git_repo = git_entry.exists();
    let is_wt = is_git_worktree(dir);
    if !is_git_repo {
        return WorkspaceGitInfo {
            is_git_repo: false,
            is_worktree: false,
            branch: None,
            dirty_count: 0,
            remote_url: None,
            remote_repo: None,
        };
    }

    let branch = Command::new("git")
        .args(["-C", &dir.to_string_lossy(), "rev-parse", "--abbrev-ref", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty());

    let remote_url = Command::new("git")
        .args(["-C", &dir.to_string_lossy(), "remote", "get-url", "origin"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty());
    let remote_repo = remote_url.as_deref().and_then(parse_remote_slug);

    let dirty_count = Command::new("git")
        .args(["-C", &dir.to_string_lossy(), "status", "--porcelain"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter(|l| !l.trim().is_empty())
                .count()
        })
        .unwrap_or(0);

    WorkspaceGitInfo {
        is_git_repo,
        is_worktree: is_wt,
        branch,
        dirty_count,
        remote_url,
        remote_repo,
    }
}

fn has_verify_skill_or_harness(dir: &Path) -> bool {
    for rel in [".agents/skills", ".claude/skills"] {
        let p = dir.join(rel);
        if let Ok(entries) = fs::read_dir(p) {
            for e in entries.flatten() {
                let n = e.file_name().to_string_lossy().to_lowercase();
                if n.starts_with("verify-") || n.contains("verification") {
                    return true;
                }
            }
        }
    }
    dir.join("web/scripts/e2e-cdp.ts").is_file() || dir.join("scripts/e2e-cdp.ts").is_file()
}

fn inspect_matt(dir: &Path, git: &WorkspaceGitInfo) -> WorkspaceMattInfo {
    let remote_low = git
        .remote_url
        .as_deref()
        .unwrap_or("")
        .to_ascii_lowercase();
    let detected_tracker = if dir.join(".scratch").is_dir() && remote_low.is_empty() {
        "local"
    } else if remote_low.contains("github.com") {
        "github"
    } else if remote_low.contains("gitlab") {
        "gitlab"
    } else {
        "local"
    }
    .to_string();

    let is_monorepo = dir.join("pnpm-workspace.yaml").is_file()
        || fs::read_to_string(dir.join("package.json"))
            .map(|s| s.contains("\"workspaces\""))
            .unwrap_or(false);

    let issue_tracker_md = dir.join("docs/agents/issue-tracker.md").is_file();
    let triage_labels_md = dir.join("docs/agents/triage-labels.md").is_file();
    let domain_md = dir.join("docs/agents/domain.md").is_file();
    let adr_dir = dir.join("docs/adr").is_dir();

    let has_agent_skills_block = ["CLAUDE.md", "AGENTS.md"].iter().any(|f| {
        fs::read_to_string(dir.join(f))
            .map(|s| s.contains("## Agent skills"))
            .unwrap_or(false)
    });

    let configured = issue_tracker_md && domain_md && has_agent_skills_block;
    WorkspaceMattInfo {
        configured,
        detected_tracker,
        is_monorepo,
        issue_tracker_md,
        triage_labels_md,
        domain_md,
        adr_dir,
        has_agent_skills_block,
        has_verify_skill: has_verify_skill_or_harness(dir),
    }
}

pub fn inspect_pstack_global(home: &Path) -> PstackGlobalStatus {
    let agents_p = home.join(".agents/pstack-models.md");
    let claude_p = home.join(".claude/rules/pstack-models.md");
    let cursor_p = home.join(".cursor/rules/pstack-models.mdc");
    let agents_file = agents_p.is_file();
    let claude_file = claude_p.is_file();
    let cursor_file = cursor_p.is_file();

    let budget = fs::read_to_string(&agents_p)
        .or_else(|_| fs::read_to_string(&claude_p))
        .ok()
        .and_then(|raw| {
            raw.lines()
                .find_map(|l| l.trim().strip_prefix("# budget:").map(|b| b.trim().to_string()))
        });

    PstackGlobalStatus {
        agents_file,
        claude_file,
        cursor_file,
        synced: agents_file && claude_file && cursor_file,
        budget,
    }
}

pub fn sync_pstack_global(home: &Path) -> Result<PstackGlobalStatus> {
    let agents_p = home.join(".agents/pstack-models.md");
    let claude_p = home.join(".claude/rules/pstack-models.md");
    let cursor_p = home.join(".cursor/rules/pstack-models.mdc");

    let raw_body = if agents_p.is_file() {
        fs::read_to_string(&agents_p)?
    } else if claude_p.is_file() {
        fs::read_to_string(&claude_p)?
    } else {
        "# pstack model configuration. One line per role. Delete a line to fall back to the skill default.\n# defaults: 3\n# budget: large (xhigh)\nfeature, refactoring: inherit-parent\nbug-fix: inherit-parent\nperf-issue: inherit-parent\nhillclimb: inherit-parent\njudgment and prose: inherit-parent\nswarm workers: inherit-parent\n".to_string()
    };

    // Strip any leading frontmatter if source came from Cursor .mdc
    let clean_body = if let Some(rest) = raw_body.strip_prefix("---\n") {
        if let Some((_, after)) = rest.split_once("\n---\n") {
            after.trim_start_matches('\n').to_string()
        } else {
            raw_body.clone()
        }
    } else {
        raw_body.clone()
    };

    if let Some(parent) = agents_p.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&agents_p, &clean_body)?;

    if let Some(parent) = claude_p.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&claude_p, &clean_body)?;

    if let Some(parent) = cursor_p.parent() {
        fs::create_dir_all(parent)?;
    }
    let cursor_body = format!(
        "---\ndescription: pstack per-role model choices (overrides skill defaults)\nalwaysApply: true\n---\n{}",
        clean_body
    );
    fs::write(&cursor_p, cursor_body)?;

    Ok(inspect_pstack_global(home))
}

fn inspect_aoci(home: &Path, dir: &Path) -> WorkspaceAociInfo {
    let bin = find_aoci_binary(home);
    let binary_available = bin.is_some();
    let aoci_txt = dir.join("aoci.txt");
    let aoci_cfg = dir.join(".aoci/config.json");
    let initialized = aoci_txt.is_file() && aoci_cfg.is_file();

    if !initialized {
        return WorkspaceAociInfo {
            binary_available,
            initialized: false,
            state: "uninitialized".to_string(),
            indexed_entries: 0,
            baseline_files: 0,
            missing_entries: 0,
            detail: if binary_available {
                "尚未初始化 AOCI（可一键 Init + Scan）".to_string()
            } else {
                "未检测到 aoci 二进制".to_string()
            },
        };
    }

    // Fast structured read via `aoci --repo <dir> status --json` if binary is present
    if let Some(aoci_bin) = bin {
        if let Ok(out) = Command::new(&aoci_bin)
            .args(["--repo", &dir.to_string_lossy(), "status", "--json"])
            .output()
        {
            if out.status.success() {
                if let Ok(val) = serde_json::from_slice::<Value>(&out.stdout) {
                    let indexed_entries = val
                        .pointer("/index/entry_count")
                        .or_else(|| val.get("entry_count"))
                        .or_else(|| val.get("entries"))
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0) as usize;
                    let baseline_files = val
                        .pointer("/baseline/file_count")
                        .or_else(|| val.get("baseline_files"))
                        .or_else(|| val.get("baseline_file_count"))
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0) as usize;
                    let missing_entries = val
                        .pointer("/governance/missing")
                        .or_else(|| val.pointer("/drift/missing"))
                        .or_else(|| val.get("missing"))
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0) as usize;
                    let gov_state = val
                        .pointer("/governance/state")
                        .or_else(|| val.get("state"))
                        .or_else(|| val.get("status"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");

                    let state = if gov_state.eq_ignore_ascii_case("aligned") {
                        "aligned"
                    } else if indexed_entries == 0 {
                        "skeleton"
                    } else {
                        "drift"
                    };
                    let detail = if state == "aligned" {
                        format!("已对齐 · {} 条目 / {} 基线文件", indexed_entries, baseline_files)
                    } else if state == "skeleton" {
                        format!(
                            "骨架已就绪（0/{} 文件待建首版索引）",
                            missing_entries.max(baseline_files)
                        )
                    } else {
                        format!(
                            "存在漂移 · {} 条目（{} 待更新）",
                            indexed_entries, missing_entries
                        )
                    };
                    return WorkspaceAociInfo {
                        binary_available: true,
                        initialized: true,
                        state: state.to_string(),
                        indexed_entries,
                        baseline_files,
                        missing_entries,
                        detail,
                    };
                }
            }
        }
    }

    // Fallback pure-file inspection if `aoci status --json` format changed or binary missing
    let baseline_files = fs::read_to_string(dir.join(".aoci/baseline.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| {
            v.get("files")
                .and_then(|f| f.as_object().map(|m| m.len()).or_else(|| f.as_array().map(|a| a.len())))
        })
        .unwrap_or(0);
    let code_entries = fs::read_to_string(dir.join("aoci.code.txt"))
        .ok()
        .map(|s| {
            s.lines()
                .filter(|l| {
                    let t = l.trim();
                    !t.is_empty() && !t.starts_with('#') && !t.starts_with("===") && t.contains("F:")
                })
                .count()
        })
        .unwrap_or(0);
    let state = if code_entries == 0 { "skeleton" } else { "aligned" };
    WorkspaceAociInfo {
        binary_available,
        initialized: true,
        state: state.to_string(),
        indexed_entries: code_entries,
        baseline_files,
        missing_entries: baseline_files.saturating_sub(code_entries),
        detail: if code_entries == 0 {
            format!("骨架已就绪（0/{} 基线文件）", baseline_files)
        } else {
            format!("{} 条目 / {} 基线文件", code_entries, baseline_files)
        },
    }
}

fn inspect_docs(dir: &Path) -> WorkspaceDocsInfo {
    let agents_path = dir.join("AGENTS.md");
    let agents_md = agents_path.is_file();
    let agents_has_aoci_block = agents_md
        && fs::read_to_string(&agents_path)
            .map(|s| s.contains("<!-- aoci:begin -->"))
            .unwrap_or(false);
    WorkspaceDocsInfo {
        agents_md,
        claude_md: dir.join("CLAUDE.md").is_file(),
        context_md: dir.join("CONTEXT.md").is_file(),
        coding_standards_md: dir.join("CODING_STANDARDS.md").is_file(),
        agents_has_aoci_block,
    }
}

fn inspect_project_mcp(dir: &Path) -> WorkspaceMcpInfo {
    let mcp_path = dir.join(".mcp.json");
    let codex_path = dir.join(".codex/config.toml");
    let has_mcp_json = mcp_path.is_file();
    let has_codex_toml = codex_path.is_file();
    let mut servers = BTreeSet::new();

    if has_mcp_json {
        if let Ok(raw) = fs::read_to_string(&mcp_path) {
            if let Ok(val) = serde_json::from_str::<Value>(&raw) {
                if let Some(obj) = val.get("mcpServers").and_then(|v| v.as_object()) {
                    for k in obj.keys() {
                        servers.insert(k.clone());
                    }
                }
            }
        }
    }
    if has_codex_toml {
        if let Ok(raw) = fs::read_to_string(&codex_path) {
            if let Ok(val) = raw.parse::<toml::Value>() {
                if let Some(tbl) = val.get("mcp_servers").and_then(|v| v.as_table()) {
                    for k in tbl.keys() {
                        servers.insert(k.clone());
                    }
                }
            }
        }
    }

    WorkspaceMcpInfo {
        has_mcp_json,
        has_codex_toml,
        servers: servers.into_iter().collect(),
    }
}

fn inspect_hooks(dir: &Path, is_git_repo: bool) -> WorkspaceHooksInfo {
    let has_pre_commit = dir.join(".githooks/pre-commit").is_file();
    let configured_hooks_path = if is_git_repo {
        Command::new("git")
            .args([
                "-C",
                &dir.to_string_lossy(),
                "config",
                "--local",
                "--get",
                "core.hooksPath",
            ])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
    } else {
        None
    };
    let hooks_path_active = has_pre_commit
        && configured_hooks_path
            .as_deref()
            .map(|p| p == ".githooks" || p.ends_with("/.githooks"))
            .unwrap_or(false);

    WorkspaceHooksInfo {
        has_pre_commit,
        hooks_path_active,
        configured_hooks_path,
    }
}

pub fn inspect_workspace(
    home: &Path,
    dir: &Path,
    id: String,
    rule: Option<&WorkspaceRule>,
    manifest: &EnvManifest,
) -> WorkspaceInspection {
    let canonical = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let exists = canonical.is_dir();
    let registered = rule.is_some();
    let name = rule
        .and_then(|r| r.name.clone())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            canonical
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(&id)
                .to_string()
        });
    let profile = rule
        .map(|r| r.profile.clone())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| manifest.resolve_profile_for_dir(home, &canonical, None));

    let desired = WorkspaceDesiredGovernance {
        aoci: rule.map(|r| r.aoci).unwrap_or(false),
        hooks: rule.map(|r| r.hooks).unwrap_or(false),
        project_mcp: rule.map(|r| r.project_mcp).unwrap_or(false),
        docs_scaffold: rule.map(|r| r.docs_scaffold).unwrap_or(false),
        matt: rule.map(|r| r.matt).unwrap_or(false),
    };

    if !exists {
        return WorkspaceInspection {
            id,
            name,
            path: canonical.to_string_lossy().to_string(),
            exists: false,
            registered,
            profile,
            git: WorkspaceGitInfo {
                is_git_repo: false,
                is_worktree: false,
                branch: None,
                dirty_count: 0,
                remote_url: None,
                remote_repo: None,
            },
            matt: WorkspaceMattInfo {
                configured: false,
                detected_tracker: "local".to_string(),
                is_monorepo: false,
                issue_tracker_md: false,
                triage_labels_md: false,
                domain_md: false,
                adr_dir: false,
                has_agent_skills_block: false,
                has_verify_skill: false,
            },
            aoci: WorkspaceAociInfo {
                binary_available: find_aoci_binary(home).is_some(),
                initialized: false,
                state: "unavailable".to_string(),
                indexed_entries: 0,
                baseline_files: 0,
                missing_entries: 0,
                detail: "目录不存在".to_string(),
            },
            docs: WorkspaceDocsInfo {
                agents_md: false,
                claude_md: false,
                context_md: false,
                coding_standards_md: false,
                agents_has_aoci_block: false,
            },
            project_mcp: WorkspaceMcpInfo {
                has_mcp_json: false,
                has_codex_toml: false,
                servers: Vec::new(),
            },
            hooks: WorkspaceHooksInfo {
                has_pre_commit: false,
                hooks_path_active: false,
                configured_hooks_path: None,
            },
            overlay: WorkspaceOverlayInfo {
                has_plinth_toml: false,
                path: None,
            },
            desired,
            health: "uninitialized".to_string(),
            missing_items: vec!["目录不存在".to_string()],
        };
    }

    let git = inspect_git(&canonical);
    let matt = inspect_matt(&canonical, &git);
    let aoci = inspect_aoci(home, &canonical);
    let docs = inspect_docs(&canonical);
    let project_mcp = inspect_project_mcp(&canonical);
    let hooks = inspect_hooks(&canonical, git.is_git_repo);
    let overlay_path = discover_workspace_overlay(&canonical, home);
    let overlay = WorkspaceOverlayInfo {
        has_plinth_toml: overlay_path
            .as_ref()
            .map(|p| p.parent() == Some(canonical.as_path()))
            .unwrap_or(false),
        path: overlay_path.map(|p| p.to_string_lossy().to_string()),
    };

    let mut missing_items = Vec::new();
    if !matt.configured {
        missing_items.push(format!("Matt 套件 ({})", matt.detected_tracker));
    }
    if !docs.agents_md {
        missing_items.push("AGENTS.md".to_string());
    }
    if !docs.context_md {
        missing_items.push("CONTEXT.md".to_string());
    }
    if !docs.coding_standards_md {
        missing_items.push("CODING_STANDARDS.md".to_string());
    }
    if !aoci.initialized {
        missing_items.push("AOCI 认知地图".to_string());
    } else if aoci.state == "skeleton" {
        missing_items.push("AOCI 首次索引待构建".to_string());
    }
    if !hooks.hooks_path_active {
        missing_items.push("Pre-commit 护栏".to_string());
    }
    if !project_mcp.has_mcp_json {
        missing_items.push(".mcp.json".to_string());
    }

    let core_ready = docs.agents_md && docs.context_md && hooks.hooks_path_active && aoci.initialized;
    let any_ready = docs.agents_md
        || docs.context_md
        || aoci.initialized
        || hooks.hooks_path_active
        || project_mcp.has_mcp_json;
    let health = if core_ready {
        "healthy"
    } else if any_ready {
        "partial"
    } else {
        "uninitialized"
    }
    .to_string();

    WorkspaceInspection {
        id,
        name,
        path: canonical.to_string_lossy().to_string(),
        exists: true,
        registered,
        profile,
        git,
        matt,
        aoci,
        docs,
        project_mcp,
        hooks,
        overlay,
        desired,
        health,
        missing_items,
    }
}

fn scan_git_repos_recursive(root: &Path, depth: usize, max_depth: usize, out: &mut Vec<PathBuf>) {
    if depth > max_depth || !root.is_dir() {
        return;
    }
    if root.join(".git").exists() {
        out.push(root.to_path_buf());
        return;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with('.')
            || matches!(
                name_str.as_ref(),
                "node_modules" | "target" | "dist" | "build" | "vendor" | "__pycache__"
            )
        {
            continue;
        }
        scan_git_repos_recursive(&p, depth + 1, max_depth, out);
    }
}

/// List all workspaces declared in `env.toml` plus auto-discovered local Git repositories.
pub fn list_and_discover_workspaces(
    home: &Path,
    manifest: &EnvManifest,
) -> Vec<WorkspaceInspection> {
    let mut by_path: BTreeMap<PathBuf, WorkspaceInspection> = BTreeMap::new();
    let mut used_ids: BTreeSet<String> = BTreeSet::new();

    // 1. Registered workspaces from env.toml first (authoritative IDs & governance flags)
    for (id, rule) in &manifest.workspaces {
        let dir = expand_home(&rule.path_prefix, home);
        let canonical = fs::canonicalize(&dir).unwrap_or(dir);
        used_ids.insert(id.clone());
        let insp = inspect_workspace(home, &canonical, id.clone(), Some(rule), manifest);
        by_path.insert(canonical, insp);
    }

    // 2. Discover local repos in standard workspace roots (depth <= 2)
    let search_roots = [
        home.join("orca/workspaces"),
        home.join("code/workspaces"),
        home.join("projects"),
    ];
    let mut discovered = Vec::new();
    for root in &search_roots {
        if root.is_dir() {
            scan_git_repos_recursive(root, 0, 2, &mut discovered);
        }
    }
    for repo in discovered {
        let canonical = fs::canonicalize(&repo).unwrap_or(repo);
        if by_path.contains_key(&canonical) {
            continue;
        }
        let mut id = slugify_workspace_id(&canonical);
        if used_ids.contains(&id) {
            if let Some(parent) = canonical
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|s| s.to_str())
            {
                id = format!("{}-{}", parent.to_ascii_lowercase(), id);
            }
        }
        used_ids.insert(id.clone());
        let insp = inspect_workspace(home, &canonical, id, None, manifest);
        by_path.insert(canonical, insp);
    }

    let mut list: Vec<WorkspaceInspection> = by_path.into_values().collect();
    list.sort_by(|a, b| {
        b.registered
            .cmp(&a.registered)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    list
}

/// Non-destructively bootstrap repo-level AI infrastructure (docs scaffold, pre-commit hook,
/// project `.mcp.json`, and AOCI init + scan). Never overwrites existing hand-written docs.
pub fn bootstrap_workspace(
    home: &Path,
    workspace_id: &str,
    dir: &Path,
    rule: Option<&WorkspaceRule>,
    manifest: &EnvManifest,
    opts: &WorkspaceBootstrapOpts,
) -> Result<WorkspaceBootstrapReport> {
    let canonical = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    if !canonical.is_dir() {
        anyhow::bail!("workspace directory does not exist: {}", canonical.display());
    }

    let do_docs = opts
        .docs_scaffold
        .unwrap_or_else(|| rule.map(|r| r.docs_scaffold).unwrap_or(true));
    let do_hooks = opts
        .hooks
        .unwrap_or_else(|| rule.map(|r| r.hooks).unwrap_or(true));
    let do_mcp = opts
        .project_mcp
        .unwrap_or_else(|| rule.map(|r| r.project_mcp).unwrap_or(true));
    let do_aoci = opts
        .aoci
        .unwrap_or_else(|| rule.map(|r| r.aoci).unwrap_or(false));
    let do_matt = opts
        .matt_skills
        .unwrap_or_else(|| rule.map(|r| r.matt).unwrap_or(false));
    let include_triage = opts.matt_include_triage.unwrap_or(true);

    let mut actions_taken = Vec::new();
    let mut skipped = Vec::new();
    let mut warnings = Vec::new();

    let repo_name = canonical
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(workspace_id);

    // 1. Docs scaffold (non-destructive: only creates missing files)
    if do_docs {
        let agents_p = canonical.join("AGENTS.md");
        if !agents_p.exists() {
            fs::write(
                &agents_p,
                format!(
                    "# {} — Agent Navigation\n\n- Domain context & gotchas: `CONTEXT.md`\n- Judgement-only review criteria: `CODING_STANDARDS.md`\n",
                    repo_name
                ),
            )?;
            actions_taken.push("创建 AGENTS.md 导航指针".to_string());
        } else {
            skipped.push("AGENTS.md 已存在（保留原内容）".to_string());
        }

        let context_p = canonical.join("CONTEXT.md");
        if !context_p.exists() {
            fs::write(
                &context_p,
                format!(
                    "# {}\n\n## Architecture & Gotchas\n\n- Add non-obvious runtime constraints, build quirks, and architectural invariants here.\n",
                    repo_name
                ),
            )?;
            actions_taken.push("创建 CONTEXT.md 领域约束文档".to_string());
        } else {
            skipped.push("CONTEXT.md 已存在（保留原内容）".to_string());
        }

        let standards_p = canonical.join("CODING_STANDARDS.md");
        if !standards_p.exists() {
            fs::write(
                &standards_p,
                "# Coding Standards (Review Only)\n\nRead during code review. Mechanical checks live in linters, `.githooks/pre-commit`, and CI.\n\n## Judgement Criteria\n\n1. **Deep module boundaries**: Hide cohesive design decisions behind narrow interfaces.\n2. **Single source of truth**: Avoid duplicating config or commands already discoverable in tooling.\n",
            )?;
            actions_taken.push("创建 CODING_STANDARDS.md 评审标准".to_string());
        } else {
            skipped.push("CODING_STANDARDS.md 已存在（保留原内容）".to_string());
        }
    }

    // 2. Git pre-commit hook (.githooks/pre-commit + git config core.hooksPath .githooks)
    if do_hooks {
        let hooks_dir = canonical.join(".githooks");
        let pre_commit = hooks_dir.join("pre-commit");
        if !pre_commit.exists() {
            fs::create_dir_all(&hooks_dir)?;
            fs::write(
                &pre_commit,
                "#!/usr/bin/env bash\nset -euo pipefail\n# Managed by Plinth Workspace Bootstrap\nif [ -f \"package.json\" ] && command -v bun >/dev/null 2>&1; then\n  if grep -q '\"check\"' package.json; then\n    bun run check\n  fi\nfi\nif [ -f \"web/package.json\" ] && command -v bun >/dev/null 2>&1; then\n  if grep -q '\"check\"' web/package.json; then\n    (cd web && bun run check)\n  fi\nfi\n",
            )?;
            fs::set_permissions(&pre_commit, fs::Permissions::from_mode(0o755))?;
            actions_taken.push("创建 .githooks/pre-commit".to_string());
        } else {
            skipped.push(".githooks/pre-commit 已存在（保留原脚本）".to_string());
        }

        if canonical.join(".git").exists() {
            let status = Command::new("git")
                .args([
                    "-C",
                    &canonical.to_string_lossy(),
                    "config",
                    "--local",
                    "core.hooksPath",
                    ".githooks",
                ])
                .status();
            match status {
                Ok(s) if s.success() => {
                    actions_taken.push("启用 git core.hooksPath=.githooks".to_string());
                }
                _ => warnings.push("设置 git core.hooksPath 失败".to_string()),
            }
        }
    }

    // 3. Project-level .mcp.json (merge non-destructively so existing repo-local servers like `aoci` stay intact)
    if do_mcp {
        let prof = rule
            .map(|r| r.profile.as_str())
            .filter(|s| !s.trim().is_empty());
        let generated = export_claude_mcp_json(manifest, prof);
        let mcp_path = canonical.join(".mcp.json");
        let mut root_obj = fs::read_to_string(&mcp_path)
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        let mut merged_servers = root_obj
            .get("mcpServers")
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        if let Some(gen_servers) = generated.get("mcpServers").and_then(|v| v.as_object()) {
            for (k, v) in gen_servers {
                merged_servers.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }
        root_obj.insert("mcpServers".to_string(), Value::Object(merged_servers));
        fs::write(
            &mcp_path,
            format!("{}\n", serde_json::to_string_pretty(&Value::Object(root_obj))?),
        )?;
        actions_taken.push("对齐项目级 .mcp.json".to_string());
    }

    // 4. Matt Pocock Engineering Skills per-repo setup (docs/agents/* + docs/adr/ + ## Agent skills)
    if do_matt {
        let git_info = inspect_git(&canonical);
        let matt_info = inspect_matt(&canonical, &git_info);
        let tracker = match opts.matt_tracker.as_deref().map(str::trim) {
            Some("github") => "github",
            Some("gitlab") => "gitlab",
            Some("local") => "local",
            _ => matt_info.detected_tracker.as_str(),
        };

        let docs_agents_dir = canonical.join("docs/agents");
        fs::create_dir_all(&docs_agents_dir)?;
        let adr_dir = canonical.join("docs/adr");
        if !adr_dir.exists() {
            fs::create_dir_all(&adr_dir)?;
            actions_taken.push("创建 docs/adr/".to_string());
        }

        let vault_tpl_dir = home.join(".agents/skills-vault/setup-matt-pocock-skills");
        let load_tpl = |fname: &str, fallback: &str| -> String {
            fs::read_to_string(vault_tpl_dir.join(fname))
                .unwrap_or_else(|_| fallback.to_string())
        };

        let issue_path = docs_agents_dir.join("issue-tracker.md");
        if !issue_path.exists() {
            let (tpl_name, fallback) = match tracker {
                "github" => (
                    "issue-tracker-github.md",
                    "# Issue tracker: GitHub\n\nIssues are tracked in GitHub Issues via `gh` CLI. PRs as a request surface: no.\n",
                ),
                "gitlab" => (
                    "issue-tracker-gitlab.md",
                    "# Issue tracker: GitLab\n\nIssues are tracked in GitLab Issues via `glab` CLI. PRs as a request surface: no.\n",
                ),
                _ => (
                    "issue-tracker-local.md",
                    "# Issue tracker: Local markdown\n\nIssues are stored locally under `.scratch/<feature>/` as markdown files.\n",
                ),
            };
            fs::write(&issue_path, load_tpl(tpl_name, fallback))?;
            actions_taken.push(format!("生成 docs/agents/issue-tracker.md ({})", tracker));
        } else {
            skipped.push("docs/agents/issue-tracker.md 已存在（保留原内容）".to_string());
        }

        if include_triage {
            let triage_path = docs_agents_dir.join("triage-labels.md");
            if !triage_path.exists() {
                fs::write(
                    &triage_path,
                    load_tpl(
                        "triage-labels.md",
                        "# Triage Labels\n\nCanonical 5-label vocabulary: `needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`.\n",
                    ),
                )?;
                actions_taken.push("生成 docs/agents/triage-labels.md".to_string());
            } else {
                skipped.push("docs/agents/triage-labels.md 已存在（保留原内容）".to_string());
            }
        }

        let domain_path = docs_agents_dir.join("domain.md");
        if !domain_path.exists() {
            fs::write(
                &domain_path,
                load_tpl(
                    "domain.md",
                    "# Domain Docs\n\nSingle-context layout: read `CONTEXT.md` and `docs/adr/` before exploring or proposing changes.\n",
                ),
            )?;
            actions_taken.push("生成 docs/agents/domain.md".to_string());
        } else {
            skipped.push("docs/agents/domain.md 已存在（保留原内容）".to_string());
        }

        // Append `## Agent skills` block into CLAUDE.md (if exists) else AGENTS.md without overwriting user edits
        let target_agent_doc = if canonical.join("CLAUDE.md").is_file() {
            canonical.join("CLAUDE.md")
        } else {
            canonical.join("AGENTS.md")
        };
        let existing_doc = fs::read_to_string(&target_agent_doc).unwrap_or_default();
        if !existing_doc.contains("## Agent skills") {
            let tracker_summary = match tracker {
                "github" => match &git_info.remote_repo {
                    Some(slug) => format!("GitHub Issues (`{}`) via `gh` CLI; PRs as a request surface: off.", slug),
                    None => "GitHub Issues via `gh` CLI; PRs as a request surface: off.".to_string(),
                },
                "gitlab" => "GitLab Issues via `glab` CLI; PRs as a request surface: off.".to_string(),
                _ => "Local markdown files under `.scratch/<feature>/`.".to_string(),
            };
            let triage_block = if include_triage {
                "\n### Triage labels\n\nDefault canonical 5-label vocabulary (`needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`). See `docs/agents/triage-labels.md`.\n"
            } else {
                ""
            };
            let block = format!(
                "\n## Agent skills\n\n### Issue tracker\n\n{} See `docs/agents/issue-tracker.md`.\n{}\n### Domain docs\n\nSingle-context layout (`CONTEXT.md` + `docs/adr/`). See `docs/agents/domain.md`.\n",
                tracker_summary, triage_block
            );
            let combined = if existing_doc.trim().is_empty() {
                block.trim_start().to_string()
            } else {
                format!("{}\n{}", existing_doc.trim_end(), block)
            };
            fs::write(&target_agent_doc, combined)?;
            actions_taken.push(format!(
                "追加 ## Agent skills 区块到 {}",
                target_agent_doc
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("AGENTS.md")
            ));
        } else {
            skipped.push("## Agent skills 区块已存在（保留原内容）".to_string());
        }
    }

    // 5. AOCI init + scan
    if do_aoci {
        match run_workspace_aoci_action(home, workspace_id, &canonical, rule, manifest, "init_scan") {
            Ok(rep) if rep.ok => actions_taken.push("完成 AOCI 初始化与基线扫描".to_string()),
            Ok(rep) => warnings.push(format!("AOCI 执行告警: {}", rep.output)),
            Err(e) => warnings.push(format!("AOCI 执行失败: {}", e)),
        }
    }

    let inspection = inspect_workspace(home, &canonical, workspace_id.to_string(), rule, manifest);
    Ok(WorkspaceBootstrapReport {
        workspace_id: workspace_id.to_string(),
        path: canonical.to_string_lossy().to_string(),
        actions_taken,
        skipped,
        warnings,
        inspection,
    })
}

pub fn run_workspace_aoci_action(
    home: &Path,
    workspace_id: &str,
    dir: &Path,
    rule: Option<&WorkspaceRule>,
    manifest: &EnvManifest,
    action: &str,
) -> Result<WorkspaceAociActionReport> {
    let canonical = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let aoci_bin = find_aoci_binary(home)
        .context("aoci binary not found at ~/.local/bin/aoci or PATH")?;
    let repo_arg = canonical.to_string_lossy().to_string();

    let mut combined_out = String::new();
    let mut ok = true;

    let run_cmd = |args: &[&str]| -> Result<(bool, String)> {
        let out = Command::new(&aoci_bin)
            .args(args)
            .output()
            .with_context(|| format!("failed spawning {}", aoci_bin.display()))?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        let mut msg = stdout.trim().to_string();
        if !stderr.trim().is_empty() {
            if !msg.is_empty() {
                msg.push('\n');
            }
            msg.push_str(stderr.trim());
        }
        Ok((out.status.success(), msg))
    };

    match action {
        "init_scan" => {
            if !canonical.join(".aoci/config.json").is_file() {
                let (s, o) = run_cmd(&[
                    "--repo",
                    &repo_arg,
                    "init",
                    "--locale",
                    "zh-CN",
                    "--agent",
                    "all",
                ])?;
                combined_out.push_str(&o);
                if !s {
                    ok = false;
                }
            }
            if ok {
                let (s, o) = run_cmd(&["--repo", &repo_arg, "scan"])?;
                if !combined_out.is_empty() {
                    combined_out.push('\n');
                }
                combined_out.push_str(&o);
                ok = s;
            }
        }
        "scan" => {
            let (s, o) = run_cmd(&["--repo", &repo_arg, "scan"])?;
            combined_out = o;
            ok = s;
        }
        "verify" => {
            let (s, o) = run_cmd(&["--repo", &repo_arg, "verify"])?;
            combined_out = o;
            ok = s;
        }
        other => anyhow::bail!("unsupported AOCI action `{}` (expected init_scan|scan|verify)", other),
    }

    let inspection = inspect_workspace(home, &canonical, workspace_id.to_string(), rule, manifest);
    Ok(WorkspaceAociActionReport {
        workspace_id: workspace_id.to_string(),
        action: action.to_string(),
        ok,
        output: combined_out,
        inspection,
    })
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
            parts.push(format!("<!-- plinth:rule:{} -->\n{}", name, r.content.trim_end()));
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
