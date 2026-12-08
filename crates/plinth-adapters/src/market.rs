use crate::engine::ProjectionEngine;
use crate::skills::{expand_home, parse_frontmatter, scan_skills, SkillsReport};
use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use plinth_core::{
    extract_env_refs, EnvManifest, MarketSourceKind, MarketSourceSpec, McpServerSpec, McpTransport,
};
use uuid::Uuid;

pub const BUILTIN_SOURCE_ID: &str = "builtin-armory";
pub const LOCAL_WAREHOUSE_SOURCE_ID: &str = "local-warehouse";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum BusinessDomain {
    Engineering,
    Research,
    Design,
    Security,
    Ops,
}

impl BusinessDomain {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "engineering" | "dev" => Some(Self::Engineering),
            "research" => Some(Self::Research),
            "design" | "frontend" => Some(Self::Design),
            "security" => Some(Self::Security),
            "ops" | "operations" => Some(Self::Ops),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Engineering => "engineering",
            Self::Research => "research",
            Self::Design => "design",
            Self::Security => "security",
            Self::Ops => "ops",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum MarketItemKind {
    Mcp,
    Skill,
}

impl MarketItemKind {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "mcp" | "mcps" => Some(Self::Mcp),
            "skill" | "skills" => Some(Self::Skill),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mcp => "mcp",
            Self::Skill => "skill",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OwnershipState {
    NotOwned,
    InWarehouse,
    Equipped,
}

fn default_true_bool() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarketItem {
    pub id: String,
    pub name: String,
    pub kind: MarketItemKind,
    pub domain: BusinessDomain,
    pub summary: String,
    pub source_id: String,
    pub source_name: String,
    pub est_tokens: usize,
    pub est_tools: usize,
    pub transport: Option<String>,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub url: Option<String>,
    pub env_vars: Vec<String>,
    pub harnesses: Vec<String>,
    pub skill_content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_source_dir: Option<String>,
    pub tags: Vec<String>,
    pub ownership: OwnershipState,
    #[serde(default = "default_true_bool")]
    pub pinned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supply_chain_warning: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BusinessBlueprint {
    pub id: String,
    pub name: String,
    pub domain: BusinessDomain,
    pub summary: String,
    pub mcps: Vec<String>,
    pub skills: Vec<String>,
    pub est_tokens: usize,
    pub delta_tokens: i64,
    pub active_match_pct: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceStatus {
    pub id: String,
    pub name: String,
    pub kind: MarketSourceKind,
    pub url: String,
    pub enabled: bool,
    pub item_count: usize,
    pub status: String,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WarehouseSummary {
    pub total_owned_mcps: usize,
    pub equipped_mcps: usize,
    pub stashed_mcps: usize,
    pub total_owned_skills: usize,
    pub equipped_skills: usize,
    pub stashed_skills: usize,
    pub connected_sources: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarketCatalogView {
    pub sources: Vec<SourceStatus>,
    pub items: Vec<MarketItem>,
    pub blueprints: Vec<BusinessBlueprint>,
    pub warehouse: WarehouseSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstallMarketReport {
    pub item_id: String,
    pub kind: MarketItemKind,
    pub mode: String,
    pub ownership: OwnershipState,
    pub snapshot_id: Option<String>,
    pub applied_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApplyBlueprintReport {
    pub blueprint_id: String,
    pub name: String,
    pub equipped_mcps: Vec<String>,
    pub installed_skills: Vec<String>,
    pub snapshot_id: Option<String>,
    pub applied_count: usize,
}

/// Prepared market install mutation ready for either dry-run planning or disk commit.
pub struct PreparedMarketInstall {
    pub item: MarketItem,
    pub mode: String,
    pub candidate_manifest: EnvManifest,
    pub skill_file: Option<(PathBuf, String)>,
    pub skill_source_dir: Option<(PathBuf, PathBuf)>,
}

/// Prepared blueprint mutation ready for either dry-run planning or disk commit.
pub struct PreparedBlueprintApply {
    pub blueprint_id: String,
    pub blueprint_name: String,
    pub candidate_manifest: EnvManifest,
    pub skill_files: Vec<(PathBuf, String)>,
    pub skill_dirs: Vec<(PathBuf, PathBuf)>,
    pub installed_skills: Vec<String>,
}

struct CuratedMcpDef {
    id: &'static str,
    name: &'static str,
    domain: BusinessDomain,
    summary: &'static str,
    est_tokens: usize,
    est_tools: usize,
    transport: &'static str,
    command: Option<&'static str>,
    args: &'static [&'static str],
    url: Option<&'static str>,
    env_vars: &'static [&'static str],
    tags: &'static [&'static str],
}

struct CuratedSkillDef {
    id: &'static str,
    name: &'static str,
    domain: BusinessDomain,
    summary: &'static str,
    tags: &'static [&'static str],
}

struct BlueprintDef {
    id: &'static str,
    name: &'static str,
    domain: BusinessDomain,
    summary: &'static str,
    mcps: &'static [&'static str],
    skills: &'static [&'static str],
}

const DEFAULT_HARNESSES: &[&str] = &["claude", "codex", "antigravity", "omp"];

const CURATED_MCPS: &[CuratedMcpDef] = &[
    CuratedMcpDef {
        id: "codegraph",
        name: "CodeGraph",
        domain: BusinessDomain::Engineering,
        summary: "Symbol-level call graph, dependency analysis, and semantic code search across repositories.",
        est_tokens: 540,
        est_tools: 12,
        transport: "stdio",
        command: Some("codegraph-mcp"),
        args: &[],
        url: None,
        env_vars: &[],
        tags: &["ast", "symbols", "call-graph", "refactoring"],
    },
    CuratedMcpDef {
        id: "context7",
        name: "Context7",
        domain: BusinessDomain::Research,
        summary: "Up-to-date library documentation and version-accurate API references for frameworks.",
        est_tokens: 240,
        est_tools: 2,
        transport: "http",
        command: None,
        args: &[],
        url: Some("https://mcp.context7.com/mcp"),
        env_vars: &[],
        tags: &["docs", "sdk", "api-reference"],
    },
    CuratedMcpDef {
        id: "deepwiki",
        name: "DeepWiki",
        domain: BusinessDomain::Research,
        summary: "Architecture wikis and structured Q&A across open-source GitHub repositories.",
        est_tokens: 280,
        est_tools: 3,
        transport: "http",
        command: None,
        args: &[],
        url: Some("https://mcp.deepwiki.com/mcp"),
        env_vars: &[],
        tags: &["wiki", "oss", "architecture"],
    },
    CuratedMcpDef {
        id: "searchcode",
        name: "SearchCode",
        domain: BusinessDomain::Research,
        summary: "Fast cross-repository code search, usage lookup, and static findings retrieval.",
        est_tokens: 380,
        est_tools: 7,
        transport: "stdio",
        command: Some("searchcode-mcp"),
        args: &[],
        url: None,
        env_vars: &[],
        tags: &["search", "cross-repo", "usages"],
    },
    CuratedMcpDef {
        id: "normify",
        name: "Normify",
        domain: BusinessDomain::Engineering,
        summary: "Specification-driven module tree, dependency contract tracking, and architecture validation.",
        est_tokens: 680,
        est_tools: 18,
        transport: "stdio",
        command: Some("normify-mcp"),
        args: &[],
        url: None,
        env_vars: &[],
        tags: &["architecture", "specs", "contracts"],
    },
    CuratedMcpDef {
        id: "playwright",
        name: "Playwright",
        domain: BusinessDomain::Design,
        summary: "Headless browser automation, DOM inspection, visual screenshots, and UI verification.",
        est_tokens: 850,
        est_tools: 22,
        transport: "stdio",
        command: Some("npx"),
        args: &["-y", "@playwright/mcp@0.0.28"],
        url: None,
        env_vars: &[],
        tags: &["browser", "e2e", "ui", "screenshots"],
    },
    CuratedMcpDef {
        id: "github",
        name: "GitHub",
        domain: BusinessDomain::Engineering,
        summary: "Issues, pull requests, commit history, and repository workflows via GitHub API.",
        est_tokens: 780,
        est_tools: 20,
        transport: "stdio",
        command: Some("npx"),
        args: &["-y", "@modelcontextprotocol/server-github@2025.4.8"],
        url: None,
        env_vars: &["GITHUB_PERSONAL_ACCESS_TOKEN"],
        tags: &["git", "pr", "issues", "vcs"],
    },
    CuratedMcpDef {
        id: "postgres",
        name: "Postgres",
        domain: BusinessDomain::Engineering,
        summary: "Read-only schema introspection and parameterized SQL query diagnostics for PostgreSQL.",
        est_tokens: 320,
        est_tools: 5,
        transport: "stdio",
        command: Some("npx"),
        args: &["-y", "@modelcontextprotocol/server-postgres@0.6.2"],
        url: None,
        env_vars: &["POSTGRES_URL"],
        tags: &["sql", "database", "schema"],
    },
    CuratedMcpDef {
        id: "fetch",
        name: "Fetch",
        domain: BusinessDomain::Ops,
        summary: "Lightweight HTTP fetch and markdown extraction for web pages and runbooks.",
        est_tokens: 180,
        est_tools: 2,
        transport: "stdio",
        command: Some("uvx"),
        args: &["mcp-server-fetch==2025.4.7"],
        url: None,
        env_vars: &[],
        tags: &["http", "web", "lightweight"],
    },
    CuratedMcpDef {
        id: "figma",
        name: "Figma",
        domain: BusinessDomain::Design,
        summary: "Design token extraction, frame layouts, and component specs directly from Figma files.",
        est_tokens: 420,
        est_tools: 8,
        transport: "http",
        command: None,
        args: &[],
        url: Some("https://mcp.figma.com/mcp"),
        env_vars: &["FIGMA_ACCESS_TOKEN"],
        tags: &["design-tokens", "components", "ui"],
    },
    CuratedMcpDef {
        id: "semgrep",
        name: "Semgrep",
        domain: BusinessDomain::Security,
        summary: "Static security scanning, taint analysis, and custom policy rule checks across codebases.",
        est_tokens: 460,
        est_tools: 9,
        transport: "stdio",
        command: Some("semgrep"),
        args: &["mcp"],
        url: None,
        env_vars: &["SEMGREP_APP_TOKEN"],
        tags: &["sast", "vulnerabilities", "audit"],
    },
    CuratedMcpDef {
        id: "docker",
        name: "Docker",
        domain: BusinessDomain::Ops,
        summary: "Container lifecycle, image inspection, compose logs, and local runtime diagnostics.",
        est_tokens: 520,
        est_tools: 11,
        transport: "stdio",
        command: Some("docker"),
        args: &["mcp", "gateway", "run"],
        url: None,
        env_vars: &[],
        tags: &["containers", "infra", "runtime"],
    },
];

const CURATED_SKILLS: &[CuratedSkillDef] = &[
    CuratedSkillDef {
        id: "systematic-debugging",
        name: "systematic-debugging",
        domain: BusinessDomain::Engineering,
        summary: "Isolate software defects using structured hypothesis testing, minimal reproduction cases, and log inspection before proposing patches.",
        tags: &["debugging", "repro", "diagnostics"],
    },
    CuratedSkillDef {
        id: "test-driven-development",
        name: "test-driven-development",
        domain: BusinessDomain::Engineering,
        summary: "Author failing automated tests prior to implementation code, then iterate cleanly until assertions stay green across edge cases.",
        tags: &["tdd", "testing", "quality"],
    },
    CuratedSkillDef {
        id: "code-review",
        name: "code-review",
        domain: BusinessDomain::Security,
        summary: "Audit pull requests and local git diffs for correctness regressions, invariant violations, boundary vulnerabilities, and missing coverage.",
        tags: &["review", "audit", "diff"],
    },
    CuratedSkillDef {
        id: "brainstorming",
        name: "brainstorming",
        domain: BusinessDomain::Design,
        summary: "Explore product requirements, architectural alternatives, and UX tradeoffs interactively before committing to concrete technical specifications.",
        tags: &["design", "architecture", "planning"],
    },
    CuratedSkillDef {
        id: "verification-before-completion",
        name: "verification-before-completion",
        domain: BusinessDomain::Ops,
        summary: "Execute final build, lint, and end-to-end runtime checks directly on target artifacts before reporting delivery status.",
        tags: &["verification", "ci", "gates"],
    },
    CuratedSkillDef {
        id: "root-cause-tracing",
        name: "root-cause-tracing",
        domain: BusinessDomain::Security,
        summary: "Walk call stacks backward from deep runtime crashes or corrupted payloads to locate and eliminate the original upstream trigger.",
        tags: &["tracing", "forensics", "incidents"],
    },
];

const BUILTIN_BLUEPRINTS: &[BlueprintDef] = &[
    BlueprintDef {
        id: "fullstack_dev",
        name: "全栈研发攻坚",
        domain: BusinessDomain::Engineering,
        summary: "Full-stack engineering kit with symbol graphs, library docs, GitHub PRs, Postgres schema checks, and TDD/debugging skills.",
        mcps: &["codegraph", "context7", "github", "postgres"],
        skills: &[
            "systematic-debugging",
            "test-driven-development",
            "code-review",
            "verification-before-completion",
        ],
    },
    BlueprintDef {
        id: "deep_research",
        name: "深度技术调研",
        domain: BusinessDomain::Research,
        summary: "Technical research loadout combining DeepWiki, Context7, SearchCode, and Fetch with brainstorming and code-review skills.",
        mcps: &["deepwiki", "context7", "searchcode", "fetch"],
        skills: &["brainstorming", "code-review"],
    },
    BlueprintDef {
        id: "frontend_craft",
        name: "前端交互与设计",
        domain: BusinessDomain::Design,
        summary: "Frontend & UI craft kit pairing Playwright visual verification, Figma design tokens, and Context7 docs.",
        mcps: &["playwright", "figma", "context7"],
        skills: &["brainstorming", "verification-before-completion"],
    },
    BlueprintDef {
        id: "security_audit",
        name: "安全审计与加固",
        domain: BusinessDomain::Security,
        summary: "Security hardening kit with Semgrep SAST, CodeGraph impact paths, GitHub review, and root-cause forensics skills.",
        mcps: &["semgrep", "codegraph", "github"],
        skills: &[
            "code-review",
            "root-cause-tracing",
            "verification-before-completion",
        ],
    },
    BlueprintDef {
        id: "lean_daily",
        name: "轻装日常极速",
        domain: BusinessDomain::Ops,
        summary: "Minimal fast-startup loadout keeping Context7 docs and final verification active while stashing heavy servers.",
        mcps: &["context7"],
        skills: &["verification-before-completion"],
    },
];

fn default_harnesses_vec() -> Vec<String> {
    DEFAULT_HARNESSES.iter().map(|s| (*s).to_string()).collect()
}

fn render_skill_markdown(id: &str, description: &str) -> String {
    format!(
        "---\nname: {}\ndescription: {}\n---\n\n# {}\n\n{}\n",
        id, description, id, description
    )
}

fn find_npx_package_arg(args: &[String]) -> Option<String> {
    let mut i = 0;
    while i < args.len() {
        let a = args[i].trim();
        if let Some(pkg) = a.strip_prefix("--package=") {
            if !pkg.is_empty() {
                return Some(pkg.to_string());
            }
            i += 1;
            continue;
        }
        if a == "-p" || a == "--package" {
            if let Some(next) = args.get(i + 1) {
                return Some(next.trim().to_string());
            }
            i += 2;
            continue;
        }
        if !a.starts_with('-') && !a.is_empty() {
            return Some(a.to_string());
        }
        i += 1;
    }
    None
}

fn find_uvx_package_arg(args: &[String]) -> Option<String> {
    let mut i = 0;
    while i < args.len() {
        let a = args[i].trim();
        if let Some(pkg) = a.strip_prefix("--from=") {
            if !pkg.is_empty() {
                return Some(pkg.to_string());
            }
            i += 1;
            continue;
        }
        if a == "--from" {
            if let Some(next) = args.get(i + 1) {
                return Some(next.trim().to_string());
            }
            i += 2;
            continue;
        }
        if !a.starts_with('-') && !a.is_empty() {
            return Some(a.to_string());
        }
        i += 1;
    }
    None
}

fn find_docker_image_arg(args: &[String]) -> Option<String> {
    let mut i = if args.first().map(|s| s.as_str()) == Some("run") {
        1
    } else {
        0
    };
    while i < args.len() {
        let a = args[i].trim();
        if a == "--" {
            return args.get(i + 1).map(|s| s.trim().to_string());
        }
        if a.starts_with('-') {
            if !a.contains('=')
                && matches!(
                    a,
                    "-e" | "--env"
                        | "--env-file"
                        | "-v"
                        | "--volume"
                        | "-p"
                        | "--publish"
                        | "--name"
                        | "--network"
                        | "--net"
                        | "-w"
                        | "--workdir"
                        | "-u"
                        | "--user"
                        | "--mount"
                        | "--entrypoint"
                        | "--platform"
                        | "--label"
                        | "-l"
                        | "--add-host"
                        | "--cap-add"
                        | "--cap-drop"
                        | "-h"
                        | "--hostname"
                        | "--memory"
                        | "-m"
                        | "--cpus"
                        | "--restart"
                        | "--log-driver"
                )
            {
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if !a.is_empty() {
            return Some(a.to_string());
        }
        i += 1;
    }
    None
}

fn has_oci_tag_or_digest(image: &str) -> bool {
    if image.contains("@sha256:") {
        return true;
    }
    image
        .rsplit_once(':')
        .map(|(_repo, tag)| !tag.is_empty() && !tag.contains('/'))
        .unwrap_or(false)
}

/// Evaluate whether an external MCP runner command/args uses pinned package versions.
pub fn assess_supply_chain(
    command: Option<&str>,
    args: &[String],
    _url: Option<&str>,
) -> (bool, Option<String>) {
    let Some(cmd) = command.map(str::trim).filter(|s| !s.is_empty()) else {
        return (true, None);
    };
    let bin = Path::new(cmd)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(cmd);

    match bin {
        "npx" | "pnpx" | "bunx" => {
            if let Some(pkg) = find_npx_package_arg(args) {
                if pkg.ends_with("@latest") {
                    return (
                        false,
                        Some(format!(
                            "Unpinned {} package `{}` uses `@latest`; pin an exact version",
                            bin, pkg
                        )),
                    );
                }
                let has_pin = match pkg.rfind('@') {
                    Some(idx) if idx > 0 => {
                        let ver = &pkg[idx + 1..];
                        !ver.is_empty() && ver != "latest"
                    }
                    _ => false,
                };
                if !has_pin {
                    return (
                        false,
                        Some(format!(
                            "Unpinned {} package `{}` lacks `@<version>` pin",
                            bin, pkg
                        )),
                    );
                }
            }
        }
        "uvx" | "pipx" => {
            if let Some(pkg) = find_uvx_package_arg(args) {
                let has_pin = pkg
                    .split_once("==")
                    .map(|(name, ver)| !name.is_empty() && !ver.is_empty() && ver != "latest")
                    .unwrap_or(false);
                if !has_pin {
                    return (
                        false,
                        Some(format!(
                            "Unpinned {} package `{}` lacks `==<version>` pin",
                            bin, pkg
                        )),
                    );
                }
            }
        }
        "docker" => {
            if args.len() >= 3 && args[0] == "mcp" && args[1] == "gateway" && args[2] == "run" {
                return (true, None);
            }
            if let Some(image) = find_docker_image_arg(args) {
                if image.ends_with(":latest") {
                    return (
                        false,
                        Some(format!(
                            "Unpinned docker image `{}` uses `:latest`; pin a version tag or @sha256: digest",
                            image
                        )),
                    );
                }
                if !has_oci_tag_or_digest(&image) {
                    return (
                        false,
                        Some(format!(
                            "Unpinned docker image `{}` lacks a version tag or @sha256: digest",
                            image
                        )),
                    );
                }
            }
        }
        "sh" | "bash" | "zsh" => {
            let joined = args.join(" ").to_ascii_lowercase();
            if joined.contains("curl ")
                || joined.contains("wget ")
                || joined.contains("npx ")
                || joined.contains("uvx ")
                || joined.contains("| sh")
                || joined.contains("| bash")
            {
                return (
                    false,
                    Some(format!(
                        "Unpinned shell runner `{}` executes dynamic remote/package command",
                        bin
                    )),
                );
            }
        }
        _ => {}
    }

    for arg in args {
        let low = arg.to_ascii_lowercase();
        if low.starts_with("git+http://")
            || low.starts_with("git+https://")
            || low.starts_with("git+ssh://")
        {
            let has_commit_sha = arg
                .split_once('#')
                .map(|(_, frag)| {
                    let sha = frag.split('&').next().unwrap_or("");
                    sha.len() == 40 && sha.chars().all(|c| c.is_ascii_hexdigit())
                })
                .unwrap_or(false);
            if !has_commit_sha {
                return (
                    false,
                    Some(format!(
                        "Unpinned git reference `{}` lacks full 40-char commit SHA pin",
                        arg
                    )),
                );
            }
        }
    }

    (true, None)
}

pub fn enforce_supply_chain_policy(
    item: &MarketItem,
    actor: &str,
    allow_unpinned: bool,
) -> Result<()> {
    if item.kind == MarketItemKind::Mcp && !item.pinned {
        let reason = item
            .supply_chain_warning
            .as_deref()
            .unwrap_or("unpinned package version");
        if actor.starts_with("agent") {
            anyhow::bail!(
                "supply-chain policy blocked unpinned package `{}` ({})",
                item.id,
                reason
            );
        } else if !allow_unpinned {
            anyhow::bail!(
                "unpinned package requires explicit confirmation (allow_unpinned=true): `{}` ({})",
                item.id,
                reason
            );
        }
    }
    Ok(())
}

fn builtin_catalog_items() -> Vec<MarketItem> {
    let mut items = Vec::with_capacity(CURATED_MCPS.len() + CURATED_SKILLS.len());
    for def in CURATED_MCPS {
        let args: Vec<String> = def.args.iter().map(|s| (*s).to_string()).collect();
        let (pinned, supply_chain_warning) = assess_supply_chain(def.command, &args, def.url);
        items.push(MarketItem {
            id: def.id.to_string(),
            name: def.name.to_string(),
            kind: MarketItemKind::Mcp,
            domain: def.domain,
            summary: def.summary.to_string(),
            source_id: BUILTIN_SOURCE_ID.to_string(),
            source_name: "Builtin Armory".to_string(),
            est_tokens: def.est_tokens,
            est_tools: def.est_tools,
            transport: Some(def.transport.to_string()),
            command: def.command.map(str::to_string),
            args,
            url: def.url.map(str::to_string),
            env_vars: def.env_vars.iter().map(|s| (*s).to_string()).collect(),
            harnesses: default_harnesses_vec(),
            skill_content: None,
            skill_source_dir: None,
            tags: def.tags.iter().map(|s| (*s).to_string()).collect(),
            ownership: OwnershipState::NotOwned,
            pinned,
            supply_chain_warning,
        });
    }
    for def in CURATED_SKILLS {
        let content = render_skill_markdown(def.id, def.summary);
        let (_, _, desc, _) = parse_frontmatter(&content);
        let est_tokens = (desc.len() + 3) / 4;
        items.push(MarketItem {
            id: def.id.to_string(),
            name: def.name.to_string(),
            kind: MarketItemKind::Skill,
            domain: def.domain,
            summary: def.summary.to_string(),
            source_id: BUILTIN_SOURCE_ID.to_string(),
            source_name: "Builtin Armory".to_string(),
            est_tokens,
            est_tools: 0,
            transport: None,
            command: None,
            args: Vec::new(),
            url: None,
            env_vars: Vec::new(),
            harnesses: default_harnesses_vec(),
            skill_content: Some(content),
            skill_source_dir: None,
            tags: def.tags.iter().map(|s| (*s).to_string()).collect(),
            ownership: OwnershipState::NotOwned,
            pinned: true,
            supply_chain_warning: None,
        });
    }
    items
}

fn safe_source_slug(id: &str) -> String {
    let cleaned: String = id
        .trim()
        .trim_start_matches('.')
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "source".into()
    } else {
        cleaned
    }
}

pub fn validate_market_source_spec(spec: &MarketSourceSpec) -> Result<()> {
    let id = spec.id.trim();
    if id.is_empty() {
        anyhow::bail!("market source `id` cannot be empty");
    }
    if id == BUILTIN_SOURCE_ID || id == LOCAL_WAREHOUSE_SOURCE_ID {
        anyhow::bail!("market source id `{}` is reserved", id);
    }
    if id == "."
        || id == ".."
        || id.contains('/')
        || id.contains('\\')
        || id.chars().any(char::is_whitespace)
    {
        anyhow::bail!("market source `id` contains invalid characters");
    }
    if spec.name.trim().is_empty() {
        anyhow::bail!("market source `name` cannot be empty");
    }
    let url = spec.url.trim();
    match spec.kind {
        MarketSourceKind::Builtin => {}
        MarketSourceKind::HttpJson => {
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                anyhow::bail!("http_json source url must start with http:// or https://");
            }
        }
        MarketSourceKind::LocalDir | MarketSourceKind::GitRepo => {
            if url.is_empty() {
                anyhow::bail!("market source `url` cannot be empty");
            }
        }
    }
    Ok(())
}

#[derive(Debug, Deserialize)]
struct RawCatalogItem {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    kind: Option<MarketItemKind>,
    #[serde(default)]
    domain: Option<String>,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    est_tokens: Option<usize>,
    #[serde(default)]
    est_tools: Option<usize>,
    #[serde(default)]
    transport: Option<String>,
    #[serde(default)]
    command: Option<String>,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    env_vars: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    #[serde(default)]
    harnesses: Vec<String>,
    #[serde(default)]
    skill_content: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
}

fn infer_domain_from_text(text: &str) -> BusinessDomain {
    let low = text.to_ascii_lowercase();
    if low.contains("security")
        || low.contains("semgrep")
        || low.contains("audit")
        || low.contains("vuln")
        || low.contains("sast")
    {
        BusinessDomain::Security
    } else if low.contains("figma")
        || low.contains("playwright")
        || low.contains("design")
        || low.contains("frontend")
        || low.contains("ui")
    {
        BusinessDomain::Design
    } else if low.contains("research")
        || low.contains("wiki")
        || low.contains("docs")
        || low.contains("search")
    {
        BusinessDomain::Research
    } else if low.contains("docker")
        || low.contains("deploy")
        || low.contains("ops")
        || low.contains("k8s")
        || low.contains("infra")
    {
        BusinessDomain::Ops
    } else {
        BusinessDomain::Engineering
    }
}

fn collect_env_var_names(
    explicit: &[String],
    env_map: &BTreeMap<String, String>,
    headers: &BTreeMap<String, String>,
    url: Option<&str>,
) -> Vec<String> {
    let mut out = Vec::new();
    let mut push_unique = |name: String| {
        if !name.is_empty() && !out.contains(&name) {
            out.push(name);
        }
    };
    for v in explicit {
        push_unique(v.clone());
    }
    for (k, v) in env_map {
        let refs = extract_env_refs(v);
        if refs.is_empty() {
            push_unique(k.clone());
        } else {
            for r in refs {
                push_unique(r);
            }
        }
    }
    for v in headers.values() {
        for r in extract_env_refs(v) {
            push_unique(r);
        }
    }
    if let Some(u) = url {
        for r in extract_env_refs(u) {
            push_unique(r);
        }
    }
    out
}

fn infer_transport_string(explicit: Option<&str>, url: Option<&str>, command: Option<&str>) -> Option<String> {
    if let Some(t) = explicit {
        return Some(t.to_ascii_lowercase());
    }
    if let Some(u) = url {
        if u.ends_with("/sse") || u.contains("/sse?") {
            return Some("sse".into());
        }
        return Some("http".into());
    }
    if command.is_some() {
        return Some("stdio".into());
    }
    None
}

fn normalize_raw_item(raw: RawCatalogItem, source_id: &str, source_name: &str) -> Result<MarketItem> {
    let id = raw
        .id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| raw.name.as_deref().map(str::trim).filter(|s| !s.is_empty()))
        .ok_or_else(|| anyhow!("catalog item missing both `id` and `name`"))?
        .to_string();
    let name = raw
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&id)
        .to_string();
    let kind = raw.kind.unwrap_or_else(|| {
        if raw.skill_content.is_some() && raw.command.is_none() && raw.url.is_none() {
            MarketItemKind::Skill
        } else {
            MarketItemKind::Mcp
        }
    });
    let summary = raw
        .summary
        .or(raw.description)
        .unwrap_or_default()
        .trim()
        .to_string();
    let domain = raw
        .domain
        .as_deref()
        .and_then(BusinessDomain::parse)
        .unwrap_or_else(|| infer_domain_from_text(&format!("{} {} {}", id, summary, raw.tags.join(" "))));

    let transport = match kind {
        MarketItemKind::Mcp => infer_transport_string(
            raw.transport.as_deref(),
            raw.url.as_deref(),
            raw.command.as_deref(),
        ),
        MarketItemKind::Skill => None,
    };

    let (est_tokens, est_tools) = match kind {
        MarketItemKind::Mcp => {
            let is_remote = matches!(transport.as_deref(), Some("http") | Some("sse"));
            let default_tok = if is_remote { 350 } else { 450 };
            let default_tools = if is_remote { 6 } else { 12 };
            (
                raw.est_tokens.filter(|&t| t > 0).unwrap_or(default_tok),
                raw.est_tools.unwrap_or(default_tools),
            )
        }
        MarketItemKind::Skill => {
            let tok = raw.est_tokens.unwrap_or_else(|| {
                if let Some(sc) = &raw.skill_content {
                    let (_, _, desc, _) = parse_frontmatter(sc);
                    let basis = if !desc.is_empty() { desc.len() } else { sc.len().min(240) };
                    ((basis + 3) / 4).max(1)
                } else {
                    ((summary.len() + 3) / 4).max(20)
                }
            });
            (tok, 0)
        }
    };

    let env_vars = collect_env_var_names(&raw.env_vars, &raw.env, &raw.headers, raw.url.as_deref());
    let harnesses = if raw.harnesses.is_empty() {
        default_harnesses_vec()
    } else {
        raw.harnesses
    };

    let skill_content = match kind {
        MarketItemKind::Skill => Some(
            raw.skill_content
                .unwrap_or_else(|| render_skill_markdown(&id, if summary.is_empty() { &name } else { &summary })),
        ),
        MarketItemKind::Mcp => raw.skill_content,
    };

    let (pinned, supply_chain_warning) = match kind {
        MarketItemKind::Mcp => {
            assess_supply_chain(raw.command.as_deref(), &raw.args, raw.url.as_deref())
        }
        MarketItemKind::Skill => (true, None),
    };

    Ok(MarketItem {
        id,
        name,
        kind,
        domain,
        summary,
        source_id: source_id.to_string(),
        source_name: source_name.to_string(),
        est_tokens,
        est_tools,
        transport,
        command: raw.command,
        args: raw.args,
        url: raw.url,
        env_vars,
        harnesses,
        skill_content,
        skill_source_dir: None,
        tags: raw.tags,
        ownership: OwnershipState::NotOwned,
        pinned,
        supply_chain_warning,
    })
}

#[derive(Debug, Deserialize)]
struct OfficialServerJson {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    packages: Vec<OfficialPackageJson>,
    #[serde(default)]
    remotes: Vec<OfficialRemoteJson>,
}

#[derive(Debug, Deserialize)]
struct OfficialPackageJson {
    #[serde(rename = "registryType", alias = "registry_type", alias = "registry_name", default)]
    registry_type: Option<String>,
    #[serde(default)]
    identifier: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    version: Option<String>,
    #[serde(rename = "environmentVariables", alias = "environment_variables", default)]
    environment_variables: Vec<OfficialEnvVarJson>,
}

#[derive(Debug, Deserialize)]
struct OfficialEnvVarJson {
    #[serde(default)]
    name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OfficialRemoteJson {
    #[serde(rename = "type", alias = "transport_type", default)]
    transport_type: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    headers: Vec<OfficialHeaderJson>,
}

#[derive(Debug, Deserialize)]
struct OfficialHeaderJson {
    #[serde(default)]
    value: Option<String>,
}

fn parse_official_server_entry(
    entry: &Value,
    source_id: &str,
    source_name: &str,
) -> Result<MarketItem> {
    let srv_val = entry.get("server").unwrap_or(entry);
    let srv: OfficialServerJson =
        serde_json::from_value(srv_val.clone()).context("invalid official server.json schema")?;

    let id = srv
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("official server.json missing `name`"))?
        .to_string();
    let name = srv
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&id)
        .to_string();
    let summary = srv.description.unwrap_or_default().trim().to_string();

    let mut command: Option<String> = None;
    let mut args: Vec<String> = Vec::new();
    let mut url: Option<String> = None;
    let transport: Option<String>;
    let mut env_vars: Vec<String> = Vec::new();

    if let Some(pkg) = srv.packages.first() {
        let pkg_id = pkg
            .identifier
            .as_deref()
            .or(pkg.name.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("official server.json `{}` package missing identifier", id))?;
        let ver = pkg
            .version
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let reg = pkg
            .registry_type
            .as_deref()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();

        match reg.as_str() {
            "npm" => {
                let pkg_arg = if pkg_id.ends_with("@latest")
                    || pkg_id.rfind('@').map(|i| i > 0).unwrap_or(false)
                {
                    pkg_id.to_string()
                } else if let Some(v) = ver.filter(|v| *v != "latest") {
                    format!("{}@{}", pkg_id, v)
                } else {
                    pkg_id.to_string()
                };
                command = Some("npx".into());
                args = vec!["-y".into(), pkg_arg];
                transport = Some("stdio".into());
            }
            "pypi" => {
                let pkg_arg = if pkg_id.contains("==") {
                    pkg_id.to_string()
                } else if let Some(v) = ver.filter(|v| *v != "latest") {
                    format!("{}=={}", pkg_id, v)
                } else {
                    pkg_id.to_string()
                };
                command = Some("uvx".into());
                args = vec![pkg_arg];
                transport = Some("stdio".into());
            }
            "oci" => {
                let image = if pkg_id.ends_with(":latest") || has_oci_tag_or_digest(pkg_id) {
                    pkg_id.to_string()
                } else if let Some(v) = ver.filter(|v| *v != "latest") {
                    format!("{}:{}", pkg_id, v)
                } else {
                    pkg_id.to_string()
                };
                command = Some("docker".into());
                args = vec!["run".into(), "--rm".into(), "-i".into(), image];
                transport = Some("stdio".into());
            }
            _ => {
                command = Some(pkg_id.to_string());
                transport = Some("stdio".into());
            }
        }
        for ev in &pkg.environment_variables {
            if let Some(n) = ev.name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                if !env_vars.iter().any(|x| x == n) {
                    env_vars.push(n.to_string());
                }
            }
        }
    } else if let Some(rem) = srv.remotes.first() {
        let r_url = rem
            .url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("official server.json `{}` remote missing `url`", id))?
            .to_string();
        let t_raw = rem
            .transport_type
            .as_deref()
            .unwrap_or("http")
            .trim()
            .to_ascii_lowercase();
        transport = Some(if t_raw == "sse" { "sse" } else { "http" }.to_string());
        for r in extract_env_refs(&r_url) {
            if !env_vars.contains(&r) {
                env_vars.push(r);
            }
        }
        for hdr in &rem.headers {
            if let Some(val) = &hdr.value {
                for r in extract_env_refs(val) {
                    if !env_vars.contains(&r) {
                        env_vars.push(r);
                    }
                }
            }
        }
        url = Some(r_url);
    } else {
        anyhow::bail!(
            "official server.json `{}` must declare at least one package or remote",
            id
        );
    }

    let is_remote = matches!(transport.as_deref(), Some("http") | Some("sse"));
    let (est_tokens, est_tools) = if is_remote { (350, 6) } else { (450, 12) };
    let (pinned, supply_chain_warning) =
        assess_supply_chain(command.as_deref(), &args, url.as_deref());

    Ok(MarketItem {
        id: id.clone(),
        name,
        kind: MarketItemKind::Mcp,
        domain: infer_domain_from_text(&format!("{} {}", id, summary)),
        summary,
        source_id: source_id.to_string(),
        source_name: source_name.to_string(),
        est_tokens,
        est_tools,
        transport,
        command,
        args,
        url,
        env_vars,
        harnesses: default_harnesses_vec(),
        skill_content: None,
        skill_source_dir: None,
        tags: vec!["mcp-registry".into()],
        ownership: OwnershipState::NotOwned,
        pinned,
        supply_chain_warning,
    })
}

pub fn parse_catalog_json(raw: &str, source_id: &str, source_name: &str) -> Result<Vec<MarketItem>> {
    let val: Value = serde_json::from_str(raw).context("invalid catalog JSON")?;
    match val {
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for entry in items {
                if entry.get("server").is_some()
                    || entry.get("packages").is_some()
                    || entry.get("remotes").is_some()
                {
                    out.push(parse_official_server_entry(&entry, source_id, source_name)?);
                } else {
                    let parsed: RawCatalogItem =
                        serde_json::from_value(entry).context("invalid catalog item schema")?;
                    out.push(normalize_raw_item(parsed, source_id, source_name)?);
                }
            }
            Ok(out)
        }
        Value::Object(mut obj) => {
            if let Some(Value::Array(servers)) = obj.remove("servers") {
                let mut out = Vec::with_capacity(servers.len());
                for entry in servers {
                    out.push(parse_official_server_entry(&entry, source_id, source_name)?);
                }
                return Ok(out);
            }
            if let Some(Value::Array(items)) = obj.remove("items") {
                let mut out = Vec::with_capacity(items.len());
                for entry in items {
                    let parsed: RawCatalogItem =
                        serde_json::from_value(entry).context("invalid catalog item schema")?;
                    out.push(normalize_raw_item(parsed, source_id, source_name)?);
                }
                return Ok(out);
            }
            let root = Value::Object(obj);
            if root.get("server").is_some()
                || root.get("$schema").is_some()
                || root.get("packages").is_some()
                || root.get("remotes").is_some()
            {
                return Ok(vec![parse_official_server_entry(
                    &root,
                    source_id,
                    source_name,
                )?]);
            }
            anyhow::bail!(
                "catalog JSON object must contain `servers`, `items`, or a valid `server.json` object"
            )
        }
        _ => anyhow::bail!(
            "catalog JSON must be an array, `/v0/servers`, `server.json`, or `{{\"items\": [...]}}`"
        ),
    }
}

fn parse_mcp_json_file(
    path: &Path,
    source_id: &str,
    source_name: &str,
) -> Result<Vec<MarketItem>> {
    let raw = fs::read_to_string(path)
        .with_context(|| format!("failed reading {}", path.display()))?;
    let val: Value = serde_json::from_str(&raw)
        .with_context(|| format!("invalid JSON in {}", path.display()))?;

    let mut out = Vec::new();
    if let Some(servers) = val.get("mcpServers").and_then(|v| v.as_object()) {
        for (srv_name, srv_val) in servers {
            let mut raw_item: RawCatalogItem = serde_json::from_value(srv_val.clone())
                .with_context(|| format!("invalid mcpServers entry `{}`", srv_name))?;
            if raw_item.id.is_none() {
                raw_item.id = Some(srv_name.clone());
            }
            if raw_item.name.is_none() {
                raw_item.name = Some(srv_name.clone());
            }
            raw_item.kind = Some(MarketItemKind::Mcp);
            out.push(normalize_raw_item(raw_item, source_id, source_name)?);
        }
        return Ok(out);
    }

    let mut raw_item: RawCatalogItem =
        serde_json::from_value(val).with_context(|| format!("invalid MCP JSON {}", path.display()))?;
    if raw_item.id.is_none() && raw_item.name.is_none() {
        let stem = path
            .file_name()
            .and_then(|s| s.to_str())
            .map(|s| s.trim_end_matches(".mcp.json"))
            .unwrap_or("mcp-item");
        raw_item.id = Some(stem.to_string());
    }
    raw_item.kind = Some(MarketItemKind::Mcp);
    out.push(normalize_raw_item(raw_item, source_id, source_name)?);
    Ok(out)
}

fn scan_skill_subdirs(
    base: &Path,
    source_id: &str,
    source_name: &str,
    out: &mut Vec<MarketItem>,
) {
    let Ok(rd) = fs::read_dir(base) else { return };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let dir = entry.path();
        let skill_md = dir.join("SKILL.md");
        if !skill_md.is_file() {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&skill_md) else { continue };
        let dir_name = entry.file_name().to_string_lossy().to_string();
        let (_, fm_name, desc, _) = parse_frontmatter(&raw);
        let name = fm_name.unwrap_or_else(|| dir_name.clone());
        let summary = if desc.trim().is_empty() {
            format!("Skill `{}` from {}", name, source_name)
        } else {
            desc.trim().to_string()
        };
        let est_tokens = if desc.trim().is_empty() {
            ((raw.len().min(200) + 3) / 4).max(1)
        } else {
            ((desc.len() + 3) / 4).max(1)
        };
        out.push(MarketItem {
            id: name.clone(),
            name,
            kind: MarketItemKind::Skill,
            domain: infer_domain_from_text(&format!("{} {}", dir_name, summary)),
            summary,
            source_id: source_id.to_string(),
            source_name: source_name.to_string(),
            est_tokens,
            est_tools: 0,
            transport: None,
            command: None,
            args: Vec::new(),
            url: None,
            env_vars: Vec::new(),
            harnesses: default_harnesses_vec(),
            skill_content: Some(raw),
            skill_source_dir: Some(dir.to_string_lossy().to_string()),
            tags: vec!["local-skill".into()],
            ownership: OwnershipState::NotOwned,
            pinned: true,
            supply_chain_warning: None,
        });
    }
}

fn scan_local_dir(dir: &Path, source_id: &str, source_name: &str) -> Result<Vec<MarketItem>> {
    if !dir.is_dir() {
        anyhow::bail!("directory not found: {}", dir.display());
    }

    let mut collected = Vec::new();
    let mut seen: BTreeSet<(MarketItemKind, String)> = BTreeSet::new();
    let mut push_unique = |item: MarketItem| {
        if seen.insert((item.kind, item.id.clone())) {
            collected.push(item);
        }
    };

    let catalog_path = dir.join("catalog.json");
    if catalog_path.is_file() {
        let raw = fs::read_to_string(&catalog_path)
            .with_context(|| format!("failed reading {}", catalog_path.display()))?;
        for item in parse_catalog_json(&raw, source_id, source_name)? {
            push_unique(item);
        }
    }

    let mut discovered_skills = Vec::new();
    scan_skill_subdirs(dir, source_id, source_name, &mut discovered_skills);
    let nested_skills = dir.join("skills");
    if nested_skills.is_dir() && !nested_skills.join("SKILL.md").is_file() {
        scan_skill_subdirs(&nested_skills, source_id, source_name, &mut discovered_skills);
    }
    for sk in discovered_skills {
        push_unique(sk);
    }

    if let Ok(rd) = fs::read_dir(dir) {
        let mut mcp_files: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.file_name()
                        .and_then(|s| s.to_str())
                        .map(|n| n.ends_with(".mcp.json"))
                        .unwrap_or(false)
            })
            .collect();
        mcp_files.sort();
        for p in mcp_files {
            for item in parse_mcp_json_file(&p, source_id, source_name)? {
                push_unique(item);
            }
        }
    }

    Ok(collected)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_file_name(format!(".plinth-tmp-{}", Uuid::new_v4()));
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

fn ingest_local_dir(home: &Path, src: &MarketSourceSpec) -> (SourceStatus, Vec<MarketItem>) {
    let raw_path = src.url.trim().strip_prefix("file://").unwrap_or(src.url.trim());
    let dir = expand_home(home, raw_path);
    match scan_local_dir(&dir, &src.id, &src.name) {
        Ok(items) => (
            SourceStatus {
                id: src.id.clone(),
                name: src.name.clone(),
                kind: src.kind.clone(),
                url: src.url.clone(),
                enabled: true,
                item_count: items.len(),
                status: "local".into(),
                last_error: None,
            },
            items,
        ),
        Err(e) => (
            SourceStatus {
                id: src.id.clone(),
                name: src.name.clone(),
                kind: src.kind.clone(),
                url: src.url.clone(),
                enabled: true,
                item_count: 0,
                status: "error".into(),
                last_error: Some(e.to_string()),
            },
            Vec::new(),
        ),
    }
}

fn ingest_http_json(
    data_dir: &Path,
    src: &MarketSourceSpec,
    refresh_remote: bool,
) -> (SourceStatus, Vec<MarketItem>) {
    let cache_path = data_dir
        .join("cache/markets")
        .join(format!("{}.json", safe_source_slug(&src.id)));

    if !refresh_remote && cache_path.is_file() {
        match fs::read_to_string(&cache_path)
            .map_err(anyhow::Error::from)
            .and_then(|raw| parse_catalog_json(&raw, &src.id, &src.name))
        {
            Ok(items) => {
                return (
                    SourceStatus {
                        id: src.id.clone(),
                        name: src.name.clone(),
                        kind: src.kind.clone(),
                        url: src.url.clone(),
                        enabled: true,
                        item_count: items.len(),
                        status: "cached".into(),
                        last_error: None,
                    },
                    items,
                );
            }
            Err(_) => {
                // Fall through to remote fetch if cache is unreadable or corrupted
            }
        }
    }

    let fetch_res: Result<(String, Vec<MarketItem>)> = (|| {
        if !(src.url.starts_with("http://") || src.url.starts_with("https://")) {
            anyhow::bail!("unsupported HTTP URL `{}`", src.url);
        }
        let out = Command::new("curl")
            .args([
                "-fsSL",
                "--connect-timeout",
                "4",
                "--max-time",
                "8",
                &src.url,
            ])
            .output()
            .context("failed spawning curl")?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            anyhow::bail!(
                "curl exited with {}: {}",
                out.status,
                if stderr.is_empty() { "request failed" } else { &stderr }
            );
        }
        let body = String::from_utf8(out.stdout).context("non-UTF8 response from registry")?;
        let items = parse_catalog_json(&body, &src.id, &src.name)?;
        Ok((body, items))
    })();

    match fetch_res {
        Ok((body, items)) => {
            let _ = write_atomic(&cache_path, body.as_bytes());
            (
                SourceStatus {
                    id: src.id.clone(),
                    name: src.name.clone(),
                    kind: src.kind.clone(),
                    url: src.url.clone(),
                    enabled: true,
                    item_count: items.len(),
                    status: "online".into(),
                    last_error: None,
                },
                items,
            )
        }
        Err(fetch_err) => {
            if cache_path.is_file() {
                if let Ok(raw) = fs::read_to_string(&cache_path) {
                    if let Ok(items) = parse_catalog_json(&raw, &src.id, &src.name) {
                        return (
                            SourceStatus {
                                id: src.id.clone(),
                                name: src.name.clone(),
                                kind: src.kind.clone(),
                                url: src.url.clone(),
                                enabled: true,
                                item_count: items.len(),
                                status: "cached".into(),
                                last_error: Some(fetch_err.to_string()),
                            },
                            items,
                        );
                    }
                }
            }
            (
                SourceStatus {
                    id: src.id.clone(),
                    name: src.name.clone(),
                    kind: src.kind.clone(),
                    url: src.url.clone(),
                    enabled: true,
                    item_count: 0,
                    status: "error".into(),
                    last_error: Some(fetch_err.to_string()),
                },
                Vec::new(),
            )
        }
    }
}

fn ingest_git_repo(
    data_dir: &Path,
    src: &MarketSourceSpec,
    refresh_remote: bool,
) -> (SourceStatus, Vec<MarketItem>) {
    let repo_dir = data_dir.join("warehouses").join(safe_source_slug(&src.id));
    let mut remote_err: Option<String> = None;
    let mut synced_online = false;

    if !repo_dir.join(".git").exists() {
        if let Some(parent) = repo_dir.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let out = Command::new("git")
            .env("GIT_TERMINAL_PROMPT", "0")
            .args([
                "-c",
                "http.lowSpeedLimit=1000",
                "-c",
                "http.lowSpeedTime=8",
                "clone",
                "--depth",
                "1",
                &src.url,
                &repo_dir.to_string_lossy(),
            ])
            .output();
        match out {
            Ok(o) if o.status.success() => synced_online = true,
            Ok(o) => {
                let stderr = String::from_utf8_lossy(&o.stderr).trim().to_string();
                remote_err = Some(format!("git clone failed: {}", stderr));
            }
            Err(e) => remote_err = Some(format!("failed spawning git: {}", e)),
        }
    } else if refresh_remote {
        let out = Command::new("git")
            .env("GIT_TERMINAL_PROMPT", "0")
            .args([
                "-c",
                "http.lowSpeedLimit=1000",
                "-c",
                "http.lowSpeedTime=8",
                "-C",
                &repo_dir.to_string_lossy(),
                "pull",
                "--ff-only",
            ])
            .output();
        match out {
            Ok(o) if o.status.success() => synced_online = true,
            Ok(o) => {
                let stderr = String::from_utf8_lossy(&o.stderr).trim().to_string();
                remote_err = Some(format!("git pull failed: {}", stderr));
            }
            Err(e) => remote_err = Some(format!("failed spawning git: {}", e)),
        }
    }

    if repo_dir.is_dir() && (repo_dir.join(".git").exists() || remote_err.is_none()) {
        match scan_local_dir(&repo_dir, &src.id, &src.name) {
            Ok(items) => {
                let status = if synced_online { "online" } else { "cached" };
                return (
                    SourceStatus {
                        id: src.id.clone(),
                        name: src.name.clone(),
                        kind: src.kind.clone(),
                        url: src.url.clone(),
                        enabled: true,
                        item_count: items.len(),
                        status: status.into(),
                        last_error: remote_err,
                    },
                    items,
                );
            }
            Err(scan_err) => {
                let msg = remote_err
                    .map(|e| format!("{}; {}", e, scan_err))
                    .unwrap_or_else(|| scan_err.to_string());
                return (
                    SourceStatus {
                        id: src.id.clone(),
                        name: src.name.clone(),
                        kind: src.kind.clone(),
                        url: src.url.clone(),
                        enabled: true,
                        item_count: 0,
                        status: "error".into(),
                        last_error: Some(msg),
                    },
                    Vec::new(),
                );
            }
        }
    }

    (
        SourceStatus {
            id: src.id.clone(),
            name: src.name.clone(),
            kind: src.kind.clone(),
            url: src.url.clone(),
            enabled: true,
            item_count: 0,
            status: "error".into(),
            last_error: remote_err.or_else(|| Some("git repository checkout unavailable".into())),
        },
        Vec::new(),
    )
}

fn mcp_ownership(id: &str, manifest: &EnvManifest, resolved: &EnvManifest) -> OwnershipState {
    match manifest.mcp_servers.get(id) {
        Some(spec) if spec.enabled && resolved.mcp_servers.contains_key(id) => {
            OwnershipState::Equipped
        }
        Some(_) => OwnershipState::InWarehouse,
        None => OwnershipState::NotOwned,
    }
}

fn skill_ownership(name: &str, installed_skills: &BTreeMap<String, (bool, usize, PathBuf)>) -> OwnershipState {
    match installed_skills.get(name) {
        Some((true, _, _)) => OwnershipState::Equipped,
        Some((false, _, _)) => OwnershipState::InWarehouse,
        None => OwnershipState::NotOwned,
    }
}

fn estimate_manifest_mcp_tokens(spec: &McpServerSpec) -> (usize, usize) {
    match spec.inferred_transport() {
        McpTransport::Stdio => (450, 12),
        McpTransport::Http | McpTransport::Sse => (350, 6),
    }
}

fn spec_to_local_warehouse_item(
    id: &str,
    spec: &McpServerSpec,
    ownership: OwnershipState,
) -> MarketItem {
    let (est_tokens, est_tools) = estimate_manifest_mcp_tokens(spec);
    let transport = match spec.inferred_transport() {
        McpTransport::Stdio => "stdio",
        McpTransport::Http => "http",
        McpTransport::Sse => "sse",
    }
    .to_string();
    let env_vars = collect_env_var_names(&spec.env_vars, &spec.env, &spec.headers, spec.url.as_deref());
    let summary = spec
        .url
        .as_ref()
        .map(|u| format!("Local MCP endpoint {}", u))
        .or_else(|| spec.command.as_ref().map(|c| format!("Local MCP command `{}`", c)))
        .unwrap_or_else(|| "Local MCP server".into());
    let (pinned, supply_chain_warning) =
        assess_supply_chain(spec.command.as_deref(), &spec.args, spec.url.as_deref());
    MarketItem {
        id: id.to_string(),
        name: id.to_string(),
        kind: MarketItemKind::Mcp,
        domain: infer_domain_from_text(&format!("{} {}", id, summary)),
        summary,
        source_id: LOCAL_WAREHOUSE_SOURCE_ID.to_string(),
        source_name: "Local Warehouse".to_string(),
        est_tokens,
        est_tools,
        transport: Some(transport),
        command: spec.command.clone(),
        args: spec.args.clone(),
        url: spec.url.clone(),
        env_vars,
        harnesses: spec.harnesses.clone(),
        skill_content: None,
        skill_source_dir: None,
        tags: vec!["local".into()],
        ownership,
        pinned,
        supply_chain_warning,
    }
}

fn upsert_market_item(
    order: &mut Vec<(MarketItemKind, String)>,
    by_key: &mut BTreeMap<(MarketItemKind, String), MarketItem>,
    item: MarketItem,
) {
    let key = (item.kind, item.id.clone());
    if !by_key.contains_key(&key) {
        order.push(key.clone());
    }
    by_key.insert(key, item);
}

fn collect_all_catalog_items(
    home: &Path,
    data_dir: &Path,
    manifest: &EnvManifest,
    refresh_remote: bool,
) -> (Vec<SourceStatus>, Vec<MarketItem>, SkillsReport) {
    let resolved = manifest.resolved(None);
    let skills_report = scan_skills(home, manifest);

    let mut installed_skill_map: BTreeMap<String, (bool, usize, PathBuf)> = BTreeMap::new();
    for sk in &skills_report.skills {
        installed_skill_map.insert(
            sk.name.clone(),
            (sk.enabled, sk.estimated_frontmatter_tokens, sk.path.clone()),
        );
    }

    let builtin_items = builtin_catalog_items();
    let mut sources = vec![SourceStatus {
        id: BUILTIN_SOURCE_ID.into(),
        name: "Builtin Armory".into(),
        kind: MarketSourceKind::Builtin,
        url: "builtin://armory".into(),
        enabled: true,
        item_count: builtin_items.len(),
        status: "builtin".into(),
        last_error: None,
    }];

    // Store items keyed by (kind, id) while preserving deterministic insertion order.
    let mut order: Vec<(MarketItemKind, String)> = Vec::new();
    let mut by_key: BTreeMap<(MarketItemKind, String), MarketItem> = BTreeMap::new();

    for item in builtin_items {
        upsert_market_item(&mut order, &mut by_key, item);
    }

    for src in &manifest.market_sources {
        if src.id == BUILTIN_SOURCE_ID {
            continue;
        }
        if !src.enabled {
            sources.push(SourceStatus {
                id: src.id.clone(),
                name: src.name.clone(),
                kind: src.kind.clone(),
                url: src.url.clone(),
                enabled: false,
                item_count: 0,
                status: match src.kind {
                    MarketSourceKind::Builtin => "builtin",
                    MarketSourceKind::LocalDir => "local",
                    MarketSourceKind::HttpJson | MarketSourceKind::GitRepo => "cached",
                }
                .into(),
                last_error: None,
            });
            continue;
        }
        let (status, src_items) = match src.kind {
            MarketSourceKind::Builtin => {
                let items = builtin_catalog_items();
                (
                    SourceStatus {
                        id: src.id.clone(),
                        name: src.name.clone(),
                        kind: src.kind.clone(),
                        url: src.url.clone(),
                        enabled: true,
                        item_count: items.len(),
                        status: "builtin".into(),
                        last_error: None,
                    },
                    items,
                )
            }
            MarketSourceKind::LocalDir => ingest_local_dir(home, src),
            MarketSourceKind::HttpJson => ingest_http_json(data_dir, src, refresh_remote),
            MarketSourceKind::GitRepo => ingest_git_repo(data_dir, src, refresh_remote),
        };
        sources.push(status);
        for item in src_items {
            upsert_market_item(&mut order, &mut by_key, item);
        }
    }

    // Reconcile ownership for all catalog items + include local-warehouse MCPs and Skills.
    for (id, spec) in &manifest.mcp_servers {
        let own = mcp_ownership(id, manifest, &resolved);
        let key = (MarketItemKind::Mcp, id.clone());
        if let Some(existing) = by_key.get_mut(&key) {
            existing.ownership = own;
        } else {
            upsert_market_item(
                &mut order,
                &mut by_key,
                spec_to_local_warehouse_item(id, spec, own),
            );
        }
    }

    for sk in &skills_report.skills {
        let own = if sk.enabled {
            OwnershipState::Equipped
        } else {
            OwnershipState::InWarehouse
        };
        let key = (MarketItemKind::Skill, sk.name.clone());
        if let Some(existing) = by_key.get_mut(&key) {
            existing.ownership = own;
            existing.est_tokens = sk.estimated_frontmatter_tokens;
        } else {
            let content = fs::read_to_string(&sk.path).ok();
            let desc = content
                .as_deref()
                .map(|raw| parse_frontmatter(raw).2)
                .unwrap_or_default();
            let summary = if desc.trim().is_empty() {
                format!("Installed skill `{}`", sk.name)
            } else {
                desc.trim().to_string()
            };
            upsert_market_item(
                &mut order,
                &mut by_key,
                MarketItem {
                    id: sk.name.clone(),
                    name: sk.name.clone(),
                    kind: MarketItemKind::Skill,
                    domain: infer_domain_from_text(&format!("{} {}", sk.name, summary)),
                    summary,
                    source_id: LOCAL_WAREHOUSE_SOURCE_ID.into(),
                    source_name: "Local Warehouse".into(),
                    est_tokens: sk.estimated_frontmatter_tokens,
                    est_tools: 0,
                    transport: None,
                    command: None,
                    args: Vec::new(),
                    url: None,
                    env_vars: Vec::new(),
                    harnesses: default_harnesses_vec(),
                    skill_content: content,
                    skill_source_dir: None,
                    tags: vec!["local".into()],
                    ownership: own,
                    pinned: true,
                    supply_chain_warning: None,
                },
            );
        }
    }

    // Update ownership for remaining catalog items not in manifest/disk
    let mut items = Vec::with_capacity(order.len());
    for key in order {
        if let Some(mut item) = by_key.remove(&key) {
            item.ownership = match item.kind {
                MarketItemKind::Mcp => mcp_ownership(&item.id, manifest, &resolved),
                MarketItemKind::Skill => skill_ownership(&item.id, &installed_skill_map),
            };
            items.push(item);
        }
    }

    (sources, items, skills_report)
}

fn compute_blueprints(
    manifest: &EnvManifest,
    items: &[MarketItem],
    skills_report: &SkillsReport,
) -> Vec<BusinessBlueprint> {
    let resolved = manifest.resolved(None);
    let mcp_tokens_by_id: BTreeMap<&str, usize> = items
        .iter()
        .filter(|i| i.kind == MarketItemKind::Mcp)
        .map(|i| (i.id.as_str(), i.est_tokens))
        .collect();
    let skill_tokens_by_id: BTreeMap<&str, usize> = items
        .iter()
        .filter(|i| i.kind == MarketItemKind::Skill)
        .map(|i| (i.id.as_str(), i.est_tokens))
        .collect();

    let protected_set: BTreeSet<&str> = manifest
        .agent_api
        .protected_mcps
        .iter()
        .map(String::as_str)
        .collect();

    let equipped_mcps: BTreeSet<&str> = resolved
        .mcp_servers
        .iter()
        .filter(|(_, s)| s.enabled)
        .map(|(k, _)| k.as_str())
        .collect();
    let equipped_skills: BTreeSet<&str> = skills_report
        .skills
        .iter()
        .filter(|s| s.enabled)
        .map(|s| s.name.as_str())
        .collect();

    let rules_bytes: usize = resolved.rules.values().map(|r| r.content.len()).sum();
    let rules_tokens = if rules_bytes == 0 {
        0
    } else {
        (rules_bytes + 3) / 4
    };

    let current_mcp_tokens: usize = equipped_mcps
        .iter()
        .map(|id| {
            mcp_tokens_by_id
                .get(id)
                .copied()
                .unwrap_or_else(|| estimate_manifest_mcp_tokens(&resolved.mcp_servers[*id]).0)
        })
        .sum();
    let current_skill_tokens: usize = skills_report
        .skills
        .iter()
        .filter(|s| s.enabled)
        .map(|s| s.estimated_frontmatter_tokens)
        .sum();
    let current_total_tokens = current_mcp_tokens + current_skill_tokens + rules_tokens;

    BUILTIN_BLUEPRINTS
        .iter()
        .map(|bp| {
            let bp_mcp_set: BTreeSet<&str> = bp.mcps.iter().copied().collect();
            let bp_skill_set: BTreeSet<&str> = bp.skills.iter().copied().collect();

            let bp_mcp_tokens: usize = bp
                .mcps
                .iter()
                .map(|id| mcp_tokens_by_id.get(id).copied().unwrap_or(400))
                .sum();
            let bp_skill_tokens: usize = bp
                .skills
                .iter()
                .map(|id| skill_tokens_by_id.get(id).copied().unwrap_or(25))
                .sum();
            let est_tokens = bp_mcp_tokens + bp_skill_tokens;

            // Projected total tokens on this machine if this blueprint is applied.
            let mut projected_tokens = bp_mcp_tokens + rules_tokens;
            for prot_id in &protected_set {
                if equipped_mcps.contains(prot_id) && !bp_mcp_set.contains(prot_id) {
                    projected_tokens += mcp_tokens_by_id
                        .get(prot_id)
                        .copied()
                        .unwrap_or_else(|| {
                            estimate_manifest_mcp_tokens(&resolved.mcp_servers[*prot_id]).0
                        });
                }
            }
            for sk in &skills_report.skills {
                if sk.enabled && !bp_skill_set.contains(sk.name.as_str()) {
                    projected_tokens += sk.estimated_frontmatter_tokens;
                }
            }
            projected_tokens += bp_skill_tokens;
            let delta_tokens = (projected_tokens as i64) - (current_total_tokens as i64);

            let matched_mcps = bp
                .mcps
                .iter()
                .filter(|id| equipped_mcps.contains(*id))
                .count();
            let matched_skills = bp
                .skills
                .iter()
                .filter(|id| equipped_skills.contains(*id))
                .count();
            let extra_non_protected = equipped_mcps
                .iter()
                .filter(|id| !bp_mcp_set.contains(*id) && !protected_set.contains(*id))
                .count();
            let denom = bp.mcps.len() + bp.skills.len() + extra_non_protected;
            let active_match_pct = if denom == 0 {
                100
            } else {
                (((matched_mcps + matched_skills) * 100) / denom).min(100) as u8
            };

            BusinessBlueprint {
                id: bp.id.to_string(),
                name: bp.name.to_string(),
                domain: bp.domain,
                summary: bp.summary.to_string(),
                mcps: bp.mcps.iter().map(|s| (*s).to_string()).collect(),
                skills: bp.skills.iter().map(|s| (*s).to_string()).collect(),
                est_tokens,
                delta_tokens,
                active_match_pct,
            }
        })
        .collect()
}

fn summarize_warehouse(sources: &[SourceStatus], items: &[MarketItem]) -> WarehouseSummary {
    let equipped_mcps = items
        .iter()
        .filter(|i| i.kind == MarketItemKind::Mcp && i.ownership == OwnershipState::Equipped)
        .count();
    let stashed_mcps = items
        .iter()
        .filter(|i| i.kind == MarketItemKind::Mcp && i.ownership == OwnershipState::InWarehouse)
        .count();
    let equipped_skills = items
        .iter()
        .filter(|i| i.kind == MarketItemKind::Skill && i.ownership == OwnershipState::Equipped)
        .count();
    let stashed_skills = items
        .iter()
        .filter(|i| i.kind == MarketItemKind::Skill && i.ownership == OwnershipState::InWarehouse)
        .count();
    let connected_sources = sources
        .iter()
        .filter(|s| s.enabled && s.status != "error")
        .count();

    WarehouseSummary {
        total_owned_mcps: equipped_mcps + stashed_mcps,
        equipped_mcps,
        stashed_mcps,
        total_owned_skills: equipped_skills + stashed_skills,
        equipped_skills,
        stashed_skills,
        connected_sources,
    }
}

pub fn build_market_catalog(
    home: &Path,
    data_dir: &Path,
    manifest: &EnvManifest,
    refresh_remote: bool,
    domain_filter: Option<BusinessDomain>,
    kind_filter: Option<MarketItemKind>,
    query: Option<&str>,
) -> MarketCatalogView {
    let (sources, all_items, skills_report) =
        collect_all_catalog_items(home, data_dir, manifest, refresh_remote);
    let blueprints = compute_blueprints(manifest, &all_items, &skills_report);
    let warehouse = summarize_warehouse(&sources, &all_items);

    let q_low = query
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);

    let items = all_items
        .into_iter()
        .filter(|item| domain_filter.map(|d| item.domain == d).unwrap_or(true))
        .filter(|item| kind_filter.map(|k| item.kind == k).unwrap_or(true))
        .filter(|item| {
            let Some(q) = &q_low else { return true };
            item.id.to_ascii_lowercase().contains(q)
                || item.name.to_ascii_lowercase().contains(q)
                || item.summary.to_ascii_lowercase().contains(q)
                || item.source_name.to_ascii_lowercase().contains(q)
                || item.tags.iter().any(|t| t.to_ascii_lowercase().contains(q))
        })
        .collect();

    MarketCatalogView {
        sources,
        items,
        blueprints,
        warehouse,
    }
}

fn build_mcp_spec_from_item(
    item: &MarketItem,
    enabled: bool,
    harnesses_override: Option<&[String]>,
) -> McpServerSpec {
    let transport = item.transport.as_deref().and_then(|t| match t {
        "stdio" => Some(McpTransport::Stdio),
        "http" => Some(McpTransport::Http),
        "sse" => Some(McpTransport::Sse),
        _ => None,
    });
    let harnesses = harnesses_override
        .filter(|h| !h.is_empty())
        .map(|h| h.to_vec())
        .unwrap_or_else(|| {
            if item.harnesses.is_empty() {
                default_harnesses_vec()
            } else {
                item.harnesses.clone()
            }
        });
    McpServerSpec {
        enabled,
        transport,
        command: item.command.clone(),
        args: item.args.clone(),
        cwd: None,
        url: item.url.clone(),
        headers: BTreeMap::new(),
        timeout_secs: None,
        env: BTreeMap::new(),
        env_vars: item.env_vars.clone(),
        enabled_tools: Vec::new(),
        disabled_tools: Vec::new(),
        harnesses,
    }
}

fn ensure_mcp_in_active_profile(manifest: &mut EnvManifest, mcp_id: &str) {
    let active = manifest.active_profile.clone();
    if let Some(prof) = manifest.profiles.get_mut(&active) {
        prof.mcp_remove.retain(|x| x != mcp_id);
        if let Some(list) = &mut prof.mcp_servers {
            if !list.iter().any(|x| x == mcp_id) {
                list.push(mcp_id.to_string());
            }
        } else if !prof.inherit_global_mcp && !prof.mcp_add.iter().any(|x| x == mcp_id) {
            prof.mcp_add.push(mcp_id.to_string());
        }
    }
}

fn set_skill_enabled_in_manifest(manifest: &mut EnvManifest, skill_id: &str, enabled: bool) {
    let active = manifest.active_profile.clone();
    if enabled {
        manifest.skills.disabled.retain(|d| d != skill_id);
        if !manifest
            .skills
            .enabled
            .iter()
            .any(|e| e == "*" || e == skill_id)
        {
            manifest.skills.enabled.push(skill_id.to_string());
        }
    } else if !manifest.skills.disabled.iter().any(|d| d == skill_id) {
        manifest.skills.disabled.push(skill_id.to_string());
    }

    if let Some(prof) = manifest.profiles.get_mut(&active) {
        if let Some(sd) = &mut prof.skills_disabled {
            if enabled {
                sd.retain(|d| d != skill_id);
            } else if !sd.iter().any(|d| d == skill_id) {
                sd.push(skill_id.to_string());
            }
        }
        if let Some(se) = &mut prof.skills_enabled {
            if enabled && !se.iter().any(|e| e == "*" || e == skill_id) {
                se.push(skill_id.to_string());
            }
        }
    }
}

fn validate_blocking_issues(manifest: &EnvManifest) -> Result<()> {
    let val = manifest.validate();
    let blocking: Vec<String> = val
        .issues
        .iter()
        .filter(|i| i.is_error || i.code == "plaintext_secret")
        .map(|i| format!("[{}] {}: {}", i.code, i.path, i.message))
        .collect();
    if !blocking.is_empty() {
        anyhow::bail!("manifest validation failed: {}", blocking.join("; "));
    }
    Ok(())
}

fn is_safe_skill_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains('\0')
        && !name.contains("..")
}

fn copy_dir_recursive_safe(src_root: &Path, dst_root: &Path) -> Result<()> {
    let canon_src_root = fs::canonicalize(src_root)
        .with_context(|| format!("failed canonicalizing skill source dir {}", src_root.display()))?;
    fs::create_dir_all(dst_root)?;
    let canon_dst_root = fs::canonicalize(dst_root)
        .with_context(|| format!("failed canonicalizing skill target dir {}", dst_root.display()))?;

    fn walk(
        canon_src_root: &Path,
        src_cur: &Path,
        canon_dst_root: &Path,
        dst_cur: &Path,
    ) -> Result<()> {
        let mut entries: Vec<_> = fs::read_dir(src_cur)?.collect::<std::result::Result<Vec<_>, _>>()?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let fname_os = entry.file_name();
            let fname = fname_os.to_string_lossy();
            if fname == ".git" {
                continue;
            }
            if fname.is_empty()
                || fname == "."
                || fname == ".."
                || fname.contains('/')
                || fname.contains('\\')
            {
                anyhow::bail!("path traversal rejected in skill entry `{}`", fname);
            }
            let src_entry = entry.path();
            let dst_entry = dst_cur.join(&fname_os);
            let meta = fs::symlink_metadata(&src_entry)?;
            if meta.file_type().is_symlink() {
                let target_canon = fs::canonicalize(&src_entry).with_context(|| {
                    format!("unsafe or broken symlink in skill dir: {}", src_entry.display())
                })?;
                if !target_canon.starts_with(canon_src_root) {
                    anyhow::bail!(
                        "path traversal blocked: symlink {} escapes skill source root",
                        src_entry.display()
                    );
                }
                let tmeta = fs::metadata(&target_canon)?;
                if tmeta.is_dir() {
                    fs::create_dir_all(&dst_entry)?;
                    let dst_canon = fs::canonicalize(&dst_entry)?;
                    if !dst_canon.starts_with(canon_dst_root) {
                        anyhow::bail!("path traversal blocked at destination {}", dst_entry.display());
                    }
                    walk(canon_src_root, &target_canon, canon_dst_root, &dst_entry)?;
                } else if tmeta.is_file() {
                    let bytes = fs::read(&target_canon)?;
                    write_atomic(&dst_entry, &bytes)?;
                    let mode = tmeta.permissions().mode() & 0o777;
                    let _ = fs::set_permissions(&dst_entry, fs::Permissions::from_mode(mode));
                }
            } else if meta.is_dir() {
                fs::create_dir_all(&dst_entry)?;
                let dst_canon = fs::canonicalize(&dst_entry)?;
                if !dst_canon.starts_with(canon_dst_root) {
                    anyhow::bail!("path traversal blocked at destination {}", dst_entry.display());
                }
                walk(canon_src_root, &src_entry, canon_dst_root, &dst_entry)?;
            } else if meta.is_file() {
                let bytes = fs::read(&src_entry)?;
                write_atomic(&dst_entry, &bytes)?;
                let mode = meta.permissions().mode() & 0o777;
                let _ = fs::set_permissions(&dst_entry, fs::Permissions::from_mode(mode));
            }
        }
        Ok(())
    }

    walk(&canon_src_root, &canon_src_root, &canon_dst_root, &canon_dst_root)
}

fn skill_store_file_path(home: &Path, manifest: &EnvManifest, skill_id: &str) -> PathBuf {
    let store_dir = expand_home(home, &manifest.resolved(None).skills.store_dir);
    store_dir.join(skill_id).join("SKILL.md")
}

pub fn prepare_market_install(
    home: &Path,
    data_dir: &Path,
    manifest: &EnvManifest,
    item_id: &str,
    mode: &str,
    harnesses_override: Option<Vec<String>>,
    actor: &str,
    allow_unpinned: bool,
) -> Result<PreparedMarketInstall> {
    if !matches!(mode, "equip" | "stash") {
        anyhow::bail!("invalid install mode `{}` (expected `equip` or `stash`)", mode);
    }
    let (_, all_items, _) = collect_all_catalog_items(home, data_dir, manifest, false);
    let item = all_items
        .into_iter()
        .find(|i| i.id == item_id)
        .ok_or_else(|| anyhow!("unknown market item `{}`", item_id))?;

    enforce_supply_chain_policy(&item, actor, allow_unpinned)?;

    let mut candidate = manifest.clone();
    let equip = mode == "equip";
    let mut skill_file = None;
    let mut skill_source_dir = None;

    match item.kind {
        MarketItemKind::Mcp => {
            if let Some(existing) = candidate.mcp_servers.get_mut(&item.id) {
                existing.enabled = equip;
                if let Some(hs) = harnesses_override.as_ref().filter(|h| !h.is_empty()) {
                    existing.harnesses = hs.clone();
                }
            } else {
                let spec =
                    build_mcp_spec_from_item(&item, equip, harnesses_override.as_deref());
                candidate.mcp_servers.insert(item.id.clone(), spec);
            }
            if equip {
                ensure_mcp_in_active_profile(&mut candidate, &item.id);
            }
        }
        MarketItemKind::Skill => {
            if !is_safe_skill_name(&item.id) {
                anyhow::bail!("unsafe skill name `{}`: path traversal rejected", item.id);
            }
            if let Some(src_dir) = &item.skill_source_dir {
                let store_dir = expand_home(home, &candidate.resolved(None).skills.store_dir);
                skill_source_dir = Some((PathBuf::from(src_dir), store_dir.join(&item.id)));
            } else {
                let dst = skill_store_file_path(home, &candidate, &item.id);
                if !dst.is_file() {
                    let content = item.skill_content.clone().unwrap_or_else(|| {
                        render_skill_markdown(
                            &item.id,
                            if item.summary.is_empty() {
                                &item.name
                            } else {
                                &item.summary
                            },
                        )
                    });
                    skill_file = Some((dst, content));
                }
            }
            set_skill_enabled_in_manifest(&mut candidate, &item.id, equip);
        }
    }

    validate_blocking_issues(&candidate)?;
    Ok(PreparedMarketInstall {
        item,
        mode: mode.to_string(),
        candidate_manifest: candidate,
        skill_file,
        skill_source_dir,
    })
}

pub fn execute_prepared_market_install(
    manifest: &mut EnvManifest,
    manifest_path: &Path,
    engine: &ProjectionEngine,
    prepared: PreparedMarketInstall,
    audit_event_type: &str,
    actor: &str,
) -> Result<InstallMarketReport> {
    if let Some((src_dir, dst_dir)) = &prepared.skill_source_dir {
        copy_dir_recursive_safe(src_dir, dst_dir)?;
    } else if let Some((path, content)) = &prepared.skill_file {
        let unchanged = fs::read_to_string(path).ok().as_deref() == Some(content.as_str());
        if !unchanged {
            write_atomic(path, content.as_bytes())?;
        }
    }

    let prev_manifest_toml = fs::read_to_string(manifest_path).ok();
    prepared.candidate_manifest.save(manifest_path)?;
    *manifest = prepared.candidate_manifest;

    let apply_reason = format!("{}:{}:{}", actor, prepared.mode, prepared.item.id);
    let apply_rep =
        engine.apply_with_prev_manifest(manifest, &apply_reason, prev_manifest_toml.as_deref())?;

    let target = match prepared.item.kind {
        MarketItemKind::Mcp => format!("mcp_servers.{}", prepared.item.id),
        MarketItemKind::Skill => format!("skills.{}", prepared.item.id),
    };
    let _ = engine.db.log_audit(
        audit_event_type,
        actor,
        &target,
        &format!(
            "{} `{}` (mode={})",
            prepared.item.kind.as_str(),
            prepared.item.id,
            prepared.mode
        ),
        0.0,
        true,
    );

    let resolved = manifest.resolved(None);
    let ownership = match prepared.item.kind {
        MarketItemKind::Mcp => mcp_ownership(&prepared.item.id, manifest, &resolved),
        MarketItemKind::Skill => {
            if resolved.skills.is_skill_enabled(&prepared.item.id) {
                OwnershipState::Equipped
            } else {
                OwnershipState::InWarehouse
            }
        }
    };

    Ok(InstallMarketReport {
        item_id: prepared.item.id,
        kind: prepared.item.kind,
        mode: prepared.mode,
        ownership,
        snapshot_id: apply_rep.snapshot_id,
        applied_count: apply_rep.applied_count,
    })
}

pub fn install_market_item(
    home: &Path,
    data_dir: &Path,
    manifest: &mut EnvManifest,
    manifest_path: &Path,
    engine: &ProjectionEngine,
    item_id: &str,
    mode: &str,
    harnesses_override: Option<Vec<String>>,
    actor: &str,
    allow_unpinned: bool,
) -> Result<InstallMarketReport> {
    let prepared = prepare_market_install(
        home,
        data_dir,
        manifest,
        item_id,
        mode,
        harnesses_override,
        actor,
        allow_unpinned,
    )?;
    execute_prepared_market_install(
        manifest,
        manifest_path,
        engine,
        prepared,
        "market_install",
        actor,
    )
}

pub fn prepare_blueprint_apply(
    home: &Path,
    data_dir: &Path,
    manifest: &EnvManifest,
    blueprint_id: &str,
) -> Result<PreparedBlueprintApply> {
    let bp = BUILTIN_BLUEPRINTS
        .iter()
        .find(|b| b.id == blueprint_id)
        .ok_or_else(|| anyhow!("unknown blueprint `{}`", blueprint_id))?;

    let (_, all_items, _) = collect_all_catalog_items(home, data_dir, manifest, false);
    let by_key: BTreeMap<(MarketItemKind, String), MarketItem> = all_items
        .into_iter()
        .map(|i| ((i.kind, i.id.clone()), i))
        .collect();

    let mut candidate = manifest.clone();
    let bp_mcp_set: BTreeSet<&str> = bp.mcps.iter().copied().collect();
    let protected_set: BTreeSet<String> = candidate
        .agent_api
        .protected_mcps
        .iter()
        .cloned()
        .collect();

    for (name, spec) in candidate.mcp_servers.iter_mut() {
        if bp_mcp_set.contains(name.as_str()) {
            spec.enabled = true;
        } else if !protected_set.contains(name) {
            spec.enabled = false;
        }
    }

    for &mcp_id in bp.mcps {
        if !candidate.mcp_servers.contains_key(mcp_id) {
            let item = by_key
                .get(&(MarketItemKind::Mcp, mcp_id.to_string()))
                .ok_or_else(|| anyhow!("blueprint MCP `{}` missing from catalog", mcp_id))?;
            candidate
                .mcp_servers
                .insert(mcp_id.to_string(), build_mcp_spec_from_item(item, true, None));
        }
        ensure_mcp_in_active_profile(&mut candidate, mcp_id);
    }

    let mut skill_files = Vec::new();
    let mut skill_dirs = Vec::new();
    let mut installed_skills = Vec::new();
    for &skill_id in bp.skills {
        if !is_safe_skill_name(skill_id) {
            anyhow::bail!("unsafe skill name `{}`: path traversal rejected", skill_id);
        }
        let item_opt = by_key.get(&(MarketItemKind::Skill, skill_id.to_string()));
        if let Some(src_dir) = item_opt.and_then(|i| i.skill_source_dir.as_ref()) {
            let store_dir = expand_home(home, &candidate.resolved(None).skills.store_dir);
            skill_dirs.push((PathBuf::from(src_dir), store_dir.join(skill_id)));
        } else {
            let dst = skill_store_file_path(home, &candidate, skill_id);
            if !dst.is_file() {
                let content = item_opt
                    .and_then(|i| i.skill_content.clone())
                    .unwrap_or_else(|| render_skill_markdown(skill_id, skill_id));
                skill_files.push((dst, content));
            }
        }
        set_skill_enabled_in_manifest(&mut candidate, skill_id, true);
        installed_skills.push(skill_id.to_string());
    }

    validate_blocking_issues(&candidate)?;
    Ok(PreparedBlueprintApply {
        blueprint_id: bp.id.to_string(),
        blueprint_name: bp.name.to_string(),
        candidate_manifest: candidate,
        skill_files,
        skill_dirs,
        installed_skills,
    })
}

pub fn execute_prepared_blueprint_apply(
    manifest: &mut EnvManifest,
    manifest_path: &Path,
    engine: &ProjectionEngine,
    prepared: PreparedBlueprintApply,
    audit_event_type: &str,
    actor: &str,
) -> Result<ApplyBlueprintReport> {
    for (src_dir, dst_dir) in &prepared.skill_dirs {
        copy_dir_recursive_safe(src_dir, dst_dir)?;
    }
    for (path, content) in &prepared.skill_files {
        let unchanged = fs::read_to_string(path).ok().as_deref() == Some(content.as_str());
        if !unchanged {
            write_atomic(path, content.as_bytes())?;
        }
    }

    let prev_manifest_toml = fs::read_to_string(manifest_path).ok();
    prepared.candidate_manifest.save(manifest_path)?;
    *manifest = prepared.candidate_manifest;

    let apply_reason = format!("blueprint_apply:{}", prepared.blueprint_id);
    let apply_rep =
        engine.apply_with_prev_manifest(manifest, &apply_reason, prev_manifest_toml.as_deref())?;

    let resolved = manifest.resolved(None);
    let equipped_mcps: Vec<String> = resolved
        .mcp_servers
        .iter()
        .filter(|(_, spec)| spec.enabled)
        .map(|(name, _)| name.clone())
        .collect();

    let _ = engine.db.log_audit(
        audit_event_type,
        actor,
        &format!("blueprint.{}", prepared.blueprint_id),
        &format!(
            "Applied blueprint `{}` ({}, {} MCPs, {} skills)",
            prepared.blueprint_name,
            prepared.blueprint_id,
            equipped_mcps.len(),
            prepared.installed_skills.len()
        ),
        0.0,
        true,
    );

    Ok(ApplyBlueprintReport {
        blueprint_id: prepared.blueprint_id,
        name: prepared.blueprint_name,
        equipped_mcps,
        installed_skills: prepared.installed_skills,
        snapshot_id: apply_rep.snapshot_id,
        applied_count: apply_rep.applied_count,
    })
}

pub fn apply_business_blueprint(
    home: &Path,
    data_dir: &Path,
    manifest: &mut EnvManifest,
    manifest_path: &Path,
    engine: &ProjectionEngine,
    blueprint_id: &str,
    actor: &str,
) -> Result<ApplyBlueprintReport> {
    let prepared = prepare_blueprint_apply(home, data_dir, manifest, blueprint_id)?;
    execute_prepared_blueprint_apply(
        manifest,
        manifest_path,
        engine,
        prepared,
        "blueprint_apply",
        actor,
    )
}
