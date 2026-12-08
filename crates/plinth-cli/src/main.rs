use plinth_runtime::mcp_server;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use std::io::Read;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use plinth_adapters::{
    bootstrap_workspace, check_mcp_health, clean_stale_pid_file, compile_targets,
    detect_skill_read_from_hook, evaluate_hook_stdin, export_claude_mcp_json,
    export_portable_bundle, generate_lockfile, generate_pretooluse_snippet, import_local_manifest,
    import_portable_bundle, inspect_magpie, inspect_workspace, lint_hooks,
    list_and_discover_workspaces, project_workspace_files, render_codeowners, render_env_template,
    render_shell_hook, render_systemd_user_unit, run_audit, run_doctor, run_workspace_aoci_action,
    scan_skills, slugify_workspace_id, verify_lockfile, DaemonPidFile, PortableBundle,
    ProjectionEngine, PlinthLockfile, WorkspaceBootstrapOpts,
};
use plinth_core::{EnvManifest, ResourceClass, WorkspaceRule};
use plinth_guard::{exec_in_ro_sandbox, start_drift_guard};
use plinth_server::{run_server_with_web_dir, AppState};

#[derive(Parser)]
#[command(
    name = "plinth",
    version,
    about = "Immutable Agent Environment Control Plane (CLI + Daemon + Web Console)"
)]
struct Cli {
    /// Override home directory (useful for isolated testing)
    #[arg(long, env = "PLINTH_HOME")]
    home: Option<PathBuf>,

    /// Override plinth data directory (default: ~/.plinth)
    #[arg(long, env = "PLINTH_DATA_DIR")]
    data_dir: Option<PathBuf>,

    /// Output JSON instead of human-readable tables
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Initialize ~/.plinth/env.toml (optionally importing local harness configs)
    Init {
        #[arg(long)]
        import_local: bool,
        #[arg(long)]
        force: bool,
    },
    /// Dry-run diff of desired environment vs live filesystem
    Plan,
    /// Validate env.toml schema, secrets, hooks JSON, and cross-client variable safety
    Validate,
    /// Migrate legacy env.toml fields into canonical v1.0 grouped [budget] and [agent] tables
    Migrate {
        #[arg(long)]
        dry_run: bool,
    },
    /// Run objective Canary Eval Gate (budget, audit hygiene, symlinks, Codex trusted_hash) with optional auto-rollback
    Canary {
        #[arg(long)]
        max_tokens: Option<usize>,
        #[arg(long)]
        auto_rollback: bool,
    },
    /// Transactionally snapshot & apply manifest to all configured harnesses
    Apply,
    /// Show live harness × managed environment status matrix
    Status,
    /// Show drifted targets only
    Diff,
    /// Restore exact pre-apply byte snapshot (supports selective --harness/--path & --dry-run)
    Rollback {
        /// Snapshot ID (defaults to latest)
        snapshot_id: Option<String>,
        #[arg(long)]
        harness: Option<String>,
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(long)]
        dry_run: bool,
    },
    /// Manage snapshots (list, create, diff, prune)
    Snapshot {
        #[command(subcommand)]
        action: SnapshotAction,
    },
    /// Prune old snapshots and garbage-collect unreferenced CAS store blobs
    Gc {
        #[arg(long, default_value_t = 10)]
        keep_snapshots: usize,
        #[arg(long)]
        dry_run: bool,
    },
    /// Scan ~/.claude/backups for newest valid ~/.claude.json and optionally restore it
    Salvage {
        #[arg(long)]
        apply: bool,
    },
    /// Run environment health audit (magpie overlap, broken skills, hooks trust, token budget)
    Audit,
    /// Inspect installed skills, token bloat, duplicates, description overlaps, and security flags
    Skills {
        #[arg(long)]
        bloat: bool,
        #[arg(long)]
        conflicts: bool,
        #[arg(long)]
        security: bool,
    },
    /// Run comprehensive self-diagnostic (manifest, CAS store lock, SQLite, daemon PID, WSL2, harnesses)
    Doctor,
    /// Generate systemd --user unit or shell auto-profile wrapper
    Service {
        #[arg(value_parser = ["systemd", "shell-hook"])]
        kind: String,
        #[arg(long, default_value = "127.0.0.1:4242")]
        addr: String,
    },
    /// Run background inotify drift guard + embedded React Web Console
    Daemon {
        #[arg(long, default_value = "127.0.0.1:4242")]
        addr: SocketAddr,
        #[arg(long)]
        auto_port: bool,
        /// Serve Web Console assets live from disk (e.g. web/dist) instead of embedded bundle
        #[arg(long, env = "PLINTH_WEB_DIR")]
        web_dir: Option<PathBuf>,
    },
    /// Alias for `daemon`
    Web {
        #[arg(long, default_value = "127.0.0.1:4242")]
        addr: SocketAddr,
        #[arg(long)]
        auto_port: bool,
        /// Serve Web Console assets live from disk (e.g. web/dist) instead of embedded bundle
        #[arg(long, env = "PLINTH_WEB_DIR")]
        web_dir: Option<PathBuf>,
    },
    /// Native PreToolUse guardrail evaluator reading JSON from stdin (exits 2 when blocked, 0 when allowed)
    HookCheck,
    /// Audit hooks or generate a ready-to-wire PreToolUse guard snippet
    Hooks {
        #[arg(value_parser = ["audit", "generate-guard"])]
        action: String,
    },
    /// Manage environment profiles (list, use, resolve, diff, export-mcp)
    Profile {
        #[command(subcommand)]
        action: ProfileAction,
    },
    /// Run MCP server healthchecks (binary resolution, missing env, optional live JSON-RPC probe)
    Mcp {
        #[arg(long)]
        probe: bool,
        #[arg(long, default_value_t = 3000)]
        timeout_ms: u64,
    },
    /// Cross-machine portable bundle, lockfile, .env.example & CODEOWNERS tools
    Bundle {
        #[command(subcommand)]
        action: BundleAction,
    },
    /// Manage repo-level governance (project files, inspect, bootstrap Matt/AOCI/hooks, or run AOCI)
    Workspace {
        #[arg(long)]
        dir: Option<PathBuf>,
        #[command(subcommand)]
        action: Option<WorkspaceAction>,
    },
    /// Execute a command inside an unprivileged RO bind-mount sandbox (unshare -r -m)
    Exec {
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        cmd: Vec<String>,
    },
    /// Run native JSON-RPC 2.0 MCP Server (stdio) so Agents can inspect & equip their own loadout
    McpServe,
    /// Mine MCP & Skill invocation traces to detect Working-Set Thrashing and recommend/apply/propose optimizations
    WorkingSet {
        /// Lookback window in days
        #[arg(long, default_value_t = 30)]
        days: u64,
        /// Minimum cold-miss invocations required to recommend hotbar/skill promotion
        #[arg(long, default_value_t = 3)]
        min_hits: usize,
        /// Apply recommended hotbar & skill promotions/evictions to env.toml and re-project harnesses
        #[arg(long)]
        apply: bool,
        /// Queue a deduplicated human-approval Proposal into Web Console (state.db) if recommendations exist
        #[arg(long)]
        propose: bool,
        /// Record a lightweight Skill read trace (zero LLM cost) and exit
        #[arg(long)]
        record_skill: Option<String>,
        /// Mark `--record-skill` as a cold miss (read from skills-vault rather than active skills)
        #[arg(long)]
        cold: bool,
    },
}

#[derive(Subcommand)]
enum ProfileAction {
    List,
    Use { name: String },
    Resolve { dir: Option<PathBuf> },
    Diff { a: String, b: String },
    ExportMcp { name: Option<String> },
}

#[derive(Subcommand)]
enum SnapshotAction {
    List,
    Create {
        #[arg(long, default_value = "manual")]
        reason: String,
    },
    Diff {
        id: String,
    },
    Prune {
        #[arg(long, default_value_t = 10)]
        keep: usize,
    },
}

#[derive(Subcommand)]
enum WorkspaceAction {
    /// Inspect 7-dimension AI governance for a repo (or list all discovered repos with --all)
    Inspect {
        #[arg(long)]
        dir: Option<PathBuf>,
        #[arg(long)]
        all: bool,
    },
    /// Non-destructively bootstrap Matt skills, docs scaffold, pre-commit hooks, .mcp.json & AOCI
    Bootstrap {
        #[arg(long)]
        dir: Option<PathBuf>,
        #[arg(long)]
        id: Option<String>,
        #[arg(long)]
        profile: Option<String>,
        #[arg(long)]
        matt: bool,
        #[arg(long)]
        aoci: bool,
        #[arg(long)]
        no_docs: bool,
        #[arg(long)]
        no_hooks: bool,
        #[arg(long)]
        no_mcp: bool,
        #[arg(long, default_value = "auto")]
        tracker: String,
        #[arg(long)]
        register: bool,
    },
    /// Run AOCI init_scan, scan, or verify on a repository
    Aoci {
        #[arg(value_parser = ["init_scan", "scan", "verify"])]
        op: String,
        #[arg(long)]
        dir: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum BundleAction {
    Export {
        #[arg(short, long)]
        out: Option<PathBuf>,
    },
    Import {
        file: PathBuf,
        #[arg(long)]
        merge: bool,
    },
    Lock {
        #[arg(short, long)]
        out: Option<PathBuf>,
    },
    VerifyLock {
        file: PathBuf,
    },
    EnvTemplate,
    Codeowners {
        #[arg(long, default_value = "@platform-ai")]
        owner: String,
    },
}

fn resolve_home(cli: &Cli) -> Result<PathBuf> {
    if let Some(h) = &cli.home {
        return Ok(h.clone());
    }
    if let Some(legacy) = std::env::var_os("SUBSTRATE_HOME") {
        if !legacy.is_empty() {
            return Ok(PathBuf::from(legacy));
        }
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .context("HOME environment variable not set")
}

fn resolve_data_dir(cli: &Cli, home: &std::path::Path) -> PathBuf {
    if let Some(d) = &cli.data_dir {
        return d.clone();
    }
    if let Some(legacy_env) = std::env::var_os("SUBSTRATE_DATA_DIR") {
        if !legacy_env.is_empty() {
            return PathBuf::from(legacy_env);
        }
    }
    let primary = home.join(".plinth");
    if primary.exists() {
        return primary;
    }
    let legacy = home.join(".substrate");
    if legacy.exists() {
        return legacy;
    }
    primary
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "plinth=info".into()),
        )
        .init();

    let cli = Cli::parse();
    let home = resolve_home(&cli)?;
    let data_dir = resolve_data_dir(&cli, &home);
    let manifest_path = data_dir.join("env.toml");

    match cli.command {
        Commands::Init { import_local, force } => {
            if manifest_path.exists() && !force {
                anyhow::bail!(
                    "manifest already exists at {} (pass --force to overwrite)",
                    manifest_path.display()
                );
            }
            let manifest = if import_local {
                import_local_manifest(&home)
            } else {
                EnvManifest::default()
            };
            manifest.save(&manifest_path)?;
            let _ = ProjectionEngine::new(home.clone(), &data_dir)?;
            if cli.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "manifest_path": manifest_path,
                        "mcp_servers": manifest.mcp_servers.len(),
                        "rules": manifest.rules.len(),
                        "hooks": manifest.hooks.len(),
                    }))?
                );
            } else {
                println!(
                    "Initialized Plinth at {}\n  MCP servers: {} | Rules: {} | Hooks: {}",
                    manifest_path.display(),
                    manifest.mcp_servers.len(),
                    manifest.rules.len(),
                    manifest.hooks.len()
                );
            }
        }
        Commands::Plan => {
            let manifest = EnvManifest::load(&manifest_path)?;
            let engine = ProjectionEngine::new(home, &data_dir)?;
            let report = engine.plan(&manifest)?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "Plan (profile: {}) — {} change(s) needed:",
                    report.profile, report.changes_needed
                );
                for it in &report.items {
                    let dp = it
                        .diff_preview
                        .as_deref()
                        .map(|d| format!("  {}", d))
                        .unwrap_or_default();
                    println!(
                        "  [{:?}] {:11} {:?}  {}  ({}){}",
                        it.action,
                        it.harness,
                        it.class,
                        it.target_path.display(),
                        it.reason,
                        dp
                    );
                }
            }
        }
        Commands::Validate => {
            let manifest = EnvManifest::load(&manifest_path)?;
            let report = manifest.validate();
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "Validation: {} ({} error(s), {} warning(s))",
                    if report.valid { "VALID" } else { "INVALID" },
                    report.errors,
                    report.warnings
                );
                for iss in &report.issues {
                    println!(
                        "  [{}] ({}) {} — {}",
                        if iss.is_error { "ERR " } else { "WARN" },
                        iss.code,
                        iss.path,
                        iss.message
                    );
                }
            }
            if !report.valid {
                std::process::exit(1);
            }
        }
        Commands::Apply => {
            let manifest = EnvManifest::load(&manifest_path)?;
            let engine = ProjectionEngine::new(home, &data_dir)?;
            let report = engine.apply(&manifest, "cli_apply")?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "Applied: {} updated, {} unchanged (snapshot: {})",
                    report.applied_count,
                    report.noop_count,
                    report.snapshot_id.as_deref().unwrap_or("none")
                );
            }
        }
        Commands::Status => {
            let manifest = EnvManifest::load(&manifest_path)?;
            let engine = ProjectionEngine::new(home.clone(), &data_dir)?;
            let report = engine.status(&manifest)?;
            let mp = inspect_magpie(&home);
            if cli.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "status": report,
                        "magpie": mp,
                    }))?
                );
            } else {
                println!(
                    "Plinth Status (profile: {}) — {}/{} intact, {} drifted",
                    report.active_profile,
                    report.total_managed - report.total_drifted,
                    report.total_managed,
                    report.total_drifted
                );
                for h in &report.harnesses {
                    println!(
                        "  {:11} {}/{} intact",
                        h.harness, h.intact_count, h.managed_count
                    );
                    for t in &h.targets {
                        let mark = if t.intact { "OK   " } else { "DRIFT" };
                        println!(
                            "    [{}] {:?} {} — {}",
                            mark,
                            t.class,
                            t.target_path.display(),
                            t.detail
                        );
                    }
                }
                if mp.detected {
                    println!(
                        "Magpie Supply: {} ({})",
                        if mp.gateway.running { "ONLINE" } else { "IDLE" },
                        mp.gateway.addr.as_deref().unwrap_or("n/a")
                    );
                }
            }
        }
        Commands::Diff => {
            let manifest = EnvManifest::load(&manifest_path)?;
            let engine = ProjectionEngine::new(home, &data_dir)?;
            let drifts = engine.diff(&manifest)?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&drifts)?);
            } else if drifts.is_empty() {
                println!("No drift detected.");
            } else {
                for d in &drifts {
                    println!(
                        "DRIFT [{}] {:?} {} — {}",
                        d.harness,
                        d.class,
                        d.target_path.display(),
                        d.detail
                    );
                }
            }
        }
        Commands::Rollback {
            snapshot_id,
            harness,
            path,
            dry_run,
        } => {
            let engine = ProjectionEngine::new(home, &data_dir)?;
            let report = engine.rollback_filtered(
                snapshot_id.as_deref(),
                harness.as_deref(),
                path.as_deref(),
                dry_run,
            )?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "{} snapshot {} ({} file(s))",
                    if dry_run { "Dry-run rollback" } else { "Rolled back" },
                    report.snapshot_id,
                    report.restored_files
                );
            }
        }
        Commands::Snapshot { action } => {
            let engine = ProjectionEngine::new(home.clone(), &data_dir)?;
            match action {
                SnapshotAction::List => {
                    let list = engine.db.list_snapshots(50)?;
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&list)?);
                    } else {
                        for s in list {
                            println!("  {}  {}  [{}]", s.id, s.created_at, s.reason);
                        }
                    }
                }
                SnapshotAction::Create { reason } => {
                    let manifest = EnvManifest::load(&manifest_path)?;
                    let id = engine.create_manual_snapshot(&manifest, &reason, true)?;
                    println!("Created verified snapshot {}", id);
                }
                SnapshotAction::Diff { id } => {
                    let diffs = engine.snapshot_diff(&id)?;
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&diffs)?);
                    } else {
                        for d in diffs {
                            println!("  [{}] {}", d.status, d.target_path);
                        }
                    }
                }
                SnapshotAction::Prune { keep } => {
                    let removed = engine.db.prune_snapshots(keep)?;
                    println!("Pruned {} old snapshot(s) (kept at least {})", removed, keep.max(1));
                }
            }
        }
        Commands::Gc {
            keep_snapshots,
            dry_run,
        } => {
            let engine = ProjectionEngine::new(home, &data_dir)?;
            let rep = engine.gc(keep_snapshots, dry_run)?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&rep)?);
            } else {
                println!(
                    "GC (dry_run={}): pruned {} snapshot(s), removed {} unreferenced CAS blob(s) ({} bytes)",
                    rep.dry_run, rep.pruned_snapshots, rep.removed_blobs, rep.reclaimed_bytes
                );
            }
        }
        Commands::Salvage { apply } => {
            let engine = ProjectionEngine::new(home, &data_dir)?;
            if apply {
                let src = engine.salvage_claude_json()?;
                println!("Salvaged ~/.claude.json from {}", src.display());
            } else {
                let cands = engine.salvage_candidates();
                if cli.json {
                    println!("{}", serde_json::to_string_pretty(&cands)?);
                } else {
                    println!("Found {} salvage candidate(s):", cands.len());
                    for c in cands {
                        println!(
                            "  [{}] {} ({}B)",
                            if c.valid_syntax { "VALID  " } else { "CORRUPT" },
                            c.path.display(),
                            c.bytes
                        );
                    }
                }
            }
        }
        Commands::Audit => {
            let manifest = EnvManifest::load(&manifest_path)?;
            let report = run_audit(&home, &manifest);
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "Audit: {} finding(s) | {} installed skills",
                    report.findings.len(),
                    report.budget.total_skills_installed
                );
                for f in &report.findings {
                    println!("  [{:?}] ({}) {}: {}", f.severity, f.category, f.harness, f.message);
                }
                println!("Startup Context Token Budget:");
                for b in &report.budget.per_harness {
                    println!(
                        "  {:11} ~{:6} tokens ({} MCP, {}B rules, {} skills)",
                        b.harness, b.estimated_tokens, b.mcp_count, b.rules_bytes, b.skills_count
                    );
                }
            }
        }
        Commands::Skills {
            bloat,
            conflicts,
            security,
        } => {
            let manifest = if manifest_path.exists() {
                EnvManifest::load(&manifest_path)?
            } else {
                EnvManifest::default()
            };
            let rep = scan_skills(&home, &manifest);
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&rep)?);
            } else {
                println!(
                    "Skills: {}/{} enabled | ~{} startup frontmatter tokens | {} duplicates | {} overlaps",
                    rep.total_enabled,
                    rep.total_installed,
                    rep.total_frontmatter_tokens,
                    rep.duplicates.len(),
                    rep.overlaps.len()
                );
                if !conflicts && !security {
                    for s in rep.skills.iter().filter(|s| !bloat || !s.warnings.is_empty()).take(30) {
                        println!(
                            "  {:28} [{}] fm:~{:4}tok body:~{:5}tok ({} lines)",
                            s.name,
                            if s.enabled { "ON " } else { "OFF" },
                            s.estimated_frontmatter_tokens,
                            s.estimated_body_tokens,
                            s.body_lines
                        );
                    }
                }
                if conflicts || (!bloat && !security) {
                    for d in &rep.duplicates {
                        println!("  [DUP] {} ({} copies)", d.skill_name, d.locations.len());
                    }
                    for o in &rep.overlaps {
                        println!("  [OVERLAP] {} <-> {} (Jaccard={:.2})", o.skill_a, o.skill_b, o.similarity);
                    }
                }
                if security || (!bloat && !conflicts) {
                    for s in rep.skills.iter().filter(|s| !s.security_flags.is_empty()) {
                        for f in &s.security_flags {
                            println!("  [SECURITY] {}: {}", s.name, f);
                        }
                    }
                }
            }
        }
        Commands::Doctor => {
            let rep = run_doctor(&home, &data_dir);
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&rep)?);
            } else {
                println!(
                    "Plinth Doctor: {} (wsl2={})",
                    if rep.healthy { "HEALTHY" } else { "ISSUES FOUND" },
                    rep.is_wsl2
                );
                for c in &rep.checks {
                    println!("  [{:?}] {:16} {}", c.status, c.name, c.detail);
                }
            }
            if !rep.healthy {
                std::process::exit(1);
            }
        }
        Commands::Service { kind, addr } => {
            let exe = std::env::current_exe()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_else(|_| "plinth".into());
            if kind == "systemd" {
                print!("{}", render_systemd_user_unit(&exe, &addr));
            } else {
                print!("{}", render_shell_hook(&exe));
            }
        }
        Commands::Daemon {
            addr,
            auto_port,
            web_dir,
        }
        | Commands::Web {
            addr,
            auto_port,
            web_dir,
        } => {
            clean_stale_pid_file(&data_dir);
            let manifest = if manifest_path.exists() {
                EnvManifest::load(&manifest_path)?
            } else {
                let m = EnvManifest::default();
                m.save(&manifest_path)?;
                m
            };
            let _ = DaemonPidFile::write(&data_dir, &addr.to_string());
            let engine = Arc::new(ProjectionEngine::new(home, &data_dir)?);
            let guard = start_drift_guard(engine.clone(), manifest.clone())?;
            let state = Arc::new(AppState {
                engine,
                manifest_path,
                manifest: Mutex::new(manifest),
                guard,
            });
            let res = run_server_with_web_dir(addr, auto_port, state, web_dir).await;
            let _ = std::fs::remove_file(data_dir.join("daemon.pid"));
            res?;
        }
        Commands::HookCheck => {
            let manifest = if manifest_path.exists() {
                EnvManifest::load(&manifest_path)?
            } else {
                EnvManifest::default()
            };
            let mut buf = String::new();
            std::io::stdin().read_to_string(&mut buf)?;
            let verdict = evaluate_hook_stdin(&buf, &manifest.guardrails);
            if !verdict.allowed {
                eprintln!(
                    "[plinth-guardrail:{}] {}",
                    verdict.rule.as_deref().unwrap_or("blocked"),
                    verdict.reason.as_deref().unwrap_or("blocked by policy")
                );
                std::process::exit(verdict.exit_code);
            }
            if let Some((skill_name, was_cold_miss)) = detect_skill_read_from_hook(&buf) {
                if let Ok(db) = plinth_core::StateDb::open(&data_dir.join("state.db")) {
                    let _ = db.record_skill_trace(&skill_name, was_cold_miss, "hook_read");
                }
            }
        }
        Commands::Hooks { action } => {
            let manifest = if manifest_path.exists() {
                EnvManifest::load(&manifest_path)?
            } else {
                EnvManifest::default()
            };
            if action == "generate-guard" {
                let exe = std::env::current_exe()
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_else(|_| "plinth".into());
                println!(
                    "{}",
                    serde_json::to_string_pretty(&generate_pretooluse_snippet(&exe))?
                );
            } else {
                let rep = lint_hooks(&home, &manifest);
                if cli.json {
                    println!("{}", serde_json::to_string_pretty(&rep)?);
                } else {
                    println!("Hooks Audit: {} finding(s)", rep.findings.len());
                    for f in &rep.findings {
                        println!("  [{:?}] ({}) {}: {}", f.severity, f.category, f.harness, f.message);
                    }
                }
            }
        }
        Commands::Profile { action } => {
            let mut manifest = EnvManifest::load(&manifest_path)?;
            match action {
                ProfileAction::List => {
                    for (name, spec) in &manifest.profiles {
                        let res = manifest.resolved(Some(name));
                        let mark = if name == &manifest.active_profile { "*" } else { " " };
                        println!(
                            "{} {:16} mcps={:2} rules={:2} extends={}",
                            mark,
                            name,
                            res.mcp_servers.len(),
                            res.rules.len(),
                            spec.extends.as_deref().unwrap_or("-")
                        );
                    }
                }
                ProfileAction::Use { name } => {
                    if !manifest.profiles.contains_key(&name) {
                        anyhow::bail!("unknown profile `{}`", name);
                    }
                    let prev_toml = std::fs::read_to_string(&manifest_path).ok();
                    manifest.active_profile = name.clone();
                    manifest.save(&manifest_path)?;
                    let engine = ProjectionEngine::new(home, &data_dir)?;
                    let r = engine.apply_with_prev_manifest(
                        &manifest,
                        "profile_use",
                        prev_toml.as_deref(),
                    )?;
                    println!("Switched to profile `{}` ({} updated)", name, r.applied_count);
                }
                ProfileAction::Resolve { dir } => {
                    let target = dir.unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| home.clone()));
                    let matched = manifest.resolve_profile_for_dir(&home, &target, None);
                    println!("{}", matched);
                }
                ProfileAction::Diff { a, b } => {
                    let (am, rm, ar, rr) = manifest.profile_diff(&a, &b);
                    println!("Profile diff {} -> {}:", a, b);
                    println!("  MCP   +{:?} -{:?}", am, rm);
                    println!("  Rules +{:?} -{:?}", ar, rr);
                }
                ProfileAction::ExportMcp { name } => {
                    let val = export_claude_mcp_json(&manifest, name.as_deref());
                    println!("{}", serde_json::to_string_pretty(&val)?);
                }
            }
        }
        Commands::Mcp { probe, timeout_ms } => {
            let manifest = EnvManifest::load(&manifest_path)?;
            let rep = check_mcp_health(&manifest, probe, timeout_ms);
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&rep)?);
            } else {
                println!(
                    "MCP Health: {} healthy | {} degraded | {} unhealthy | {} disabled",
                    rep.healthy, rep.degraded, rep.unhealthy, rep.disabled
                );
                for s in &rep.servers {
                    let lat = s.latency_ms.map(|l| format!(" ({:.1}ms)", l)).unwrap_or_default();
                    let info = s.server_info.as_deref().map(|i| format!(" [{}]", i)).unwrap_or_default();
                    println!("  [{:?}] {}{}{}", s.status, s.name, info, lat);
                    for iss in &s.issues {
                        println!("      - {}", iss);
                    }
                }
            }
        }
        Commands::Bundle { action } => match action {
            BundleAction::Export { out } => {
                let manifest = EnvManifest::load(&manifest_path)?;
                let bundle = export_portable_bundle(&home, &manifest);
                let json_str = serde_json::to_string_pretty(&bundle)?;
                if let Some(p) = out {
                    std::fs::write(&p, format!("{}\n", json_str))?;
                    println!("Exported portable bundle to {} (sha256: {})", p.display(), &bundle.bundle_sha256[..12]);
                } else {
                    println!("{}", json_str);
                }
            }
            BundleAction::Import { file, merge } => {
                let raw = std::fs::read_to_string(&file)?;
                let bundle: PortableBundle = serde_json::from_str(&raw)?;
                let existing = manifest_path.exists().then(|| EnvManifest::load(&manifest_path)).transpose()?;
                if !merge && manifest_path.exists() {
                    let bak = data_dir.join(format!("env.toml.pre-import.bak"));
                    let _ = std::fs::copy(&manifest_path, &bak);
                }
                let (imported, warnings) = import_portable_bundle(&home, &bundle, existing.as_ref(), merge)?;
                imported.save(&manifest_path)?;
                println!(
                    "Imported bundle (merge={}) into {} ({} MCPs, {} rules)",
                    merge,
                    manifest_path.display(),
                    imported.mcp_servers.len(),
                    imported.rules.len()
                );
                for w in warnings {
                    println!("  [WARN] {}", w);
                }
            }
            BundleAction::Lock { out } => {
                let manifest = EnvManifest::load(&manifest_path)?;
                let lock = generate_lockfile(&home, &manifest);
                let s = toml::to_string_pretty(&lock)?;
                if let Some(p) = out {
                    std::fs::write(&p, s)?;
                    println!("Wrote lockfile to {}", p.display());
                } else {
                    println!("{}", s);
                }
            }
            BundleAction::VerifyLock { file } => {
                let manifest = EnvManifest::load(&manifest_path)?;
                let lock: PlinthLockfile = toml::from_str(&std::fs::read_to_string(&file)?)?;
                let rep = verify_lockfile(&home, &manifest, &lock);
                if cli.json {
                    println!("{}", serde_json::to_string_pretty(&rep)?);
                } else if rep.matches {
                    println!("Lockfile verified: 100% match.");
                } else {
                    println!("Lockfile drift detected ({} diff(s)):", rep.diffs.len());
                    for d in &rep.diffs {
                        println!("  - {}", d);
                    }
                }
                if !rep.matches {
                    std::process::exit(1);
                }
            }
            BundleAction::EnvTemplate => {
                let manifest = EnvManifest::load(&manifest_path)?;
                let bundle = export_portable_bundle(&home, &manifest);
                print!("{}", render_env_template(&bundle));
            }
            BundleAction::Codeowners { owner } => {
                print!("{}", render_codeowners(&owner));
            }
        },
        Commands::Workspace { dir, action } => {
            let mut manifest = EnvManifest::load(&manifest_path)?;
            let default_dir =
                dir.unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| home.clone()));
            match action {
                None => {
                    let rep = project_workspace_files(&home, &default_dir, &manifest)?;
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&rep)?);
                    } else {
                        println!(
                            "Projected {} workspace file(s) in {} (worktree={})",
                            rep.written_files.len(),
                            rep.workspace_dir.display(),
                            rep.is_worktree
                        );
                    }
                }
                Some(WorkspaceAction::Inspect { dir: sub_dir, all }) => {
                    if all {
                        let list = list_and_discover_workspaces(&home, &manifest);
                        if cli.json {
                            println!("{}", serde_json::to_string_pretty(&list)?);
                        } else {
                            for w in &list {
                                println!(
                                    "{:20} [{}] matt={} aoci={} hooks={} path={}",
                                    w.id,
                                    w.health,
                                    w.matt.configured,
                                    w.aoci.state,
                                    w.hooks.hooks_path_active,
                                    w.path
                                );
                            }
                        }
                    } else {
                        let target = sub_dir.unwrap_or(default_dir);
                        let canonical = std::fs::canonicalize(&target).unwrap_or(target);
                        let ws_id = slugify_workspace_id(&canonical);
                        let rule = manifest.workspaces.get(&ws_id);
                        let insp = inspect_workspace(&home, &canonical, ws_id, rule, &manifest);
                        if cli.json {
                            println!("{}", serde_json::to_string_pretty(&insp)?);
                        } else {
                            println!(
                                "Workspace `{}` ({}) — health={} matt={} ({}) aoci={} hooks={}",
                                insp.id,
                                insp.path,
                                insp.health,
                                insp.matt.configured,
                                insp.matt.detected_tracker,
                                insp.aoci.state,
                                insp.hooks.hooks_path_active
                            );
                        }
                    }
                }
                Some(WorkspaceAction::Bootstrap {
                    dir: sub_dir,
                    id,
                    profile,
                    matt,
                    aoci,
                    no_docs,
                    no_hooks,
                    no_mcp,
                    tracker,
                    register,
                }) => {
                    let target = sub_dir.unwrap_or(default_dir);
                    let canonical = std::fs::canonicalize(&target).unwrap_or(target);
                    let ws_id = id.unwrap_or_else(|| slugify_workspace_id(&canonical));
                    let opts = WorkspaceBootstrapOpts {
                        docs_scaffold: Some(!no_docs),
                        hooks: Some(!no_hooks),
                        project_mcp: Some(!no_mcp),
                        aoci: Some(aoci),
                        matt_skills: if matt { Some(true) } else { None },
                        matt_tracker: Some(tracker),
                        matt_include_triage: Some(true),
                    };
                    if register {
                        let existing = manifest.workspaces.get(&ws_id).cloned();
                        let prof = profile
                            .or_else(|| existing.as_ref().map(|e| e.profile.clone()))
                            .unwrap_or_else(|| manifest.active_profile.clone());
                        let rule = WorkspaceRule {
                            path_prefix: canonical.to_string_lossy().to_string(),
                            profile: prof,
                            git_remote_contains: existing.as_ref().and_then(|e| e.git_remote_contains.clone()),
                            name: existing.as_ref().and_then(|e| e.name.clone()),
                            aoci,
                            hooks: !no_hooks,
                            project_mcp: !no_mcp,
                            docs_scaffold: !no_docs,
                            matt: matt || existing.as_ref().map(|e| e.matt).unwrap_or(false),
                        };
                        manifest.workspaces.insert(ws_id.clone(), rule);
                        manifest.save(&manifest_path)?;
                    }
                    let rule = manifest.workspaces.get(&ws_id);
                    let rep = bootstrap_workspace(
                        &home,
                        &ws_id,
                        &canonical,
                        rule,
                        &manifest,
                        &opts,
                    )?;
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&rep)?);
                    } else {
                        println!(
                            "Bootstrapped workspace `{}` ({}): {} action(s), {} skipped",
                            rep.workspace_id,
                            rep.path,
                            rep.actions_taken.len(),
                            rep.skipped.len()
                        );
                        for a in &rep.actions_taken {
                            println!("  + {}", a);
                        }
                        for w in &rep.warnings {
                            println!("  [WARN] {}", w);
                        }
                    }
                }
                Some(WorkspaceAction::Aoci { op, dir: sub_dir }) => {
                    let target = sub_dir.unwrap_or(default_dir);
                    let canonical = std::fs::canonicalize(&target).unwrap_or(target);
                    let ws_id = slugify_workspace_id(&canonical);
                    let rule = manifest.workspaces.get(&ws_id);
                    let rep = run_workspace_aoci_action(
                        &home,
                        &ws_id,
                        &canonical,
                        rule,
                        &manifest,
                        &op,
                    )?;
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&rep)?);
                    } else {
                        println!(
                            "AOCI {} on `{}` -> ok={}\n{}",
                            rep.action, rep.workspace_id, rep.ok, rep.output
                        );
                    }
                    if !rep.ok {
                        std::process::exit(1);
                    }
                }
            }
        }
        Commands::Exec { cmd } => {
            let manifest = EnvManifest::load(&manifest_path)?;
            let targets = compile_targets(&home, &manifest)?;
            let ro_files: Vec<PathBuf> = targets
                .into_iter()
                .filter(|t| t.class == ResourceClass::ClassA)
                .map(|t| t.target_path)
                .collect();
            let code = exec_in_ro_sandbox(&ro_files, &cmd)?;
            std::process::exit(code);
        }
        Commands::Canary {
            max_tokens,
            auto_rollback,
        } => {
            let manifest = EnvManifest::load(&manifest_path)?;
            let cap = max_tokens.unwrap_or(manifest.max_startup_tokens);
            let audit = run_audit(&home, &manifest);
            let mut failures: Vec<String> = Vec::new();
            let startup_tokens = audit
                .budget
                .per_harness
                .iter()
                .map(|h| h.estimated_tokens)
                .max()
                .unwrap_or(0);
            if startup_tokens > cap {
                failures.push(format!(
                    "startup_tokens ({}) exceeds canary cap ({})",
                    startup_tokens, cap
                ));
            }
            for f in &audit.findings {
                if matches!(
                    f.category.as_str(),
                    "skill_security" | "skill_duplicate" | "skill_overlap" | "mcp_health"
                ) && matches!(
                    f.severity,
                    plinth_core::Severity::Error | plinth_core::Severity::Warn
                ) {
                    failures.push(format!("{}: {}", f.category, f.message));
                }
            }
            // Check broken symlinks in skills store_dir
            let store_dir = plinth_core::expand_home(&manifest.skills.store_dir, &home);
            let mut broken_links = 0usize;
            if let Ok(rd) = std::fs::read_dir(&store_dir) {
                for entry in rd.flatten() {
                    let p = entry.path();
                    if let Ok(meta) = std::fs::symlink_metadata(&p) {
                        if meta.file_type().is_symlink() && !p.exists() {
                            broken_links += 1;
                            failures.push(format!("broken skill symlink: {}", p.display()));
                        }
                    }
                }
            }
            // Check Codex hooks.json integrity when trusted_hash is configured
            let codex_cfg_path = home.join(".codex/config.toml");
            if let Ok(cfg_raw) = std::fs::read_to_string(&codex_cfg_path) {
                if cfg_raw.contains("trusted_hash") {
                    let hooks_path = home.join(".codex/hooks.json");
                    match std::fs::read_to_string(&hooks_path) {
                        Ok(raw) => {
                            if serde_json::from_str::<serde_json::Value>(&raw).is_err() {
                                failures.push("~/.codex/hooks.json is invalid JSON".into());
                            }
                        }
                        Err(_) => failures.push("~/.codex/hooks.json missing while trusted_hash is set".into()),
                    }
                }
            }

            let passed = failures.is_empty();
            let mut rolled_back = false;
            let mut restored_snapshot: Option<String> = None;
            let mut rollback_ms = 0.0f64;

            if !passed && auto_rollback {
                let engine = ProjectionEngine::new(home.clone(), &data_dir)?;
                let t0 = std::time::Instant::now();
                if let Ok(rep) = engine.rollback_filtered(None, None, None, false) {
                    rollback_ms = t0.elapsed().as_secs_f64() * 1000.0;
                    rolled_back = true;
                    restored_snapshot = Some(rep.snapshot_id);
                }
            }

            if cli.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "passed": passed,
                        "startup_tokens": startup_tokens,
                        "cap": cap,
                        "broken_symlinks": broken_links,
                        "failures": failures,
                        "auto_rollback": auto_rollback,
                        "rolled_back": rolled_back,
                        "restored_snapshot": restored_snapshot,
                        "rollback_ms": rollback_ms,
                    }))?
                );
            } else if passed {
                println!(
                    "Canary PASSED (startup_tokens={}/{}, broken_symlinks=0, failures=0).",
                    startup_tokens, cap
                );
            } else {
                println!(
                    "Canary FAILED ({} failure(s), startup_tokens={}/{}):",
                    failures.len(),
                    startup_tokens,
                    cap
                );
                for f in &failures {
                    println!("  - {}", f);
                }
                if rolled_back {
                    println!(
                        "Auto-rollback restored {:?} in {:.1}ms.",
                        restored_snapshot, rollback_ms
                    );
                }
            }
            if !passed && !rolled_back {
                std::process::exit(1);
            }
        }
        Commands::McpServe => {
            mcp_server::run_mcp_stdio_server(home, data_dir)?;
        }
        Commands::WorkingSet {
            days,
            min_hits,
            apply,
            propose,
            record_skill,
            cold,
        } => {
            if let Some(skill_name) = record_skill {
                let db = plinth_core::StateDb::open(&data_dir.join("state.db"))?;
                db.record_skill_trace(skill_name.trim(), cold, "cli_record")?;
                if cli.json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "recorded": true,
                            "skill_name": skill_name.trim(),
                            "was_cold_miss": cold,
                        }))?
                    );
                } else {
                    println!(
                        "Recorded skill trace `{}` (cold_miss={}).",
                        skill_name.trim(),
                        cold
                    );
                }
                return Ok(());
            }

            let mut manifest = EnvManifest::load(&manifest_path)
                .with_context(|| format!("failed to load {}", manifest_path.display()))?;
            let engine = ProjectionEngine::new(home.clone(), &data_dir)?;
            let now_epoch = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs() as i64;
            let since_epoch = now_epoch.saturating_sub((days as i64) * 86_400);
            let traces = engine.db.query_tool_traces(since_epoch)?;
            let skill_traces = engine.db.query_skill_traces(since_epoch)?;
            let active_skills: Vec<String> = scan_skills(&home, &manifest)
                .skills
                .into_iter()
                .filter(|s| s.enabled)
                .map(|s| s.name)
                .collect();
            let report = plinth_core::analyze_full_working_set(
                &manifest,
                &traces,
                &skill_traces,
                &active_skills,
                days,
                min_hits,
            );

            let mut queued_proposal_id: Option<String> = None;
            if propose {
                queued_proposal_id =
                    plinth_core::maybe_queue_working_set_proposal(&engine.db, &report)?;
            }

            let mut applied_snapshot: Option<String> = None;
            let mut applied_changed = false;
            let skills_changed =
                !report.skills.promote_skills.is_empty() || !report.skills.evict_skills.is_empty();
            if apply && (report.recommended_hotbar != manifest.gateway.hotbar || skills_changed) {
                let prev_toml = std::fs::read_to_string(&manifest_path).ok();
                manifest.gateway.hotbar = report.recommended_hotbar.clone();
                if let Some(agent) = manifest.agent.as_mut() {
                    agent.pinned = report.recommended_hotbar.clone();
                }
                for sk in &report.skills.promote_skills {
                    plinth_core::set_skill_enabled_in_manifest(&mut manifest, sk, true);
                }
                for sk in &report.skills.evict_skills {
                    plinth_core::set_skill_enabled_in_manifest(&mut manifest, sk, false);
                }
                manifest.save(&manifest_path)?;
                let apply_rep = engine.apply_with_prev_manifest(
                    &manifest,
                    "working_set:apply_optimization",
                    prev_toml.as_deref(),
                )?;
                applied_snapshot = apply_rep.snapshot_id;
                applied_changed = true;
            }

            if cli.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "report": report,
                        "applied": applied_changed,
                        "snapshot_id": applied_snapshot,
                        "proposal_id": queued_proposal_id,
                    }))?
                );
            } else {
                println!(
                    "Working-Set Trace Analysis ({}d window): MCP {} calls ({} hits, {} cold misses, {:.1}%, thrashing={}) | Skills {} reads ({} hits, {} cold misses, {:.1}%, thrashing={})",
                    report.window_days,
                    report.total_invocations,
                    report.hotbar_hits,
                    report.cold_misses,
                    report.cold_miss_rate * 100.0,
                    report.thrashing_detected,
                    report.skills.total_reads,
                    report.skills.active_hits,
                    report.skills.cold_misses,
                    report.skills.cold_miss_rate * 100.0,
                    report.skills.thrashing_detected,
                );
                println!("  MCP hotbar:    current={:?} promote={:?} evict={:?}", report.current_hotbar, report.promote_to_hotbar, report.evict_from_hotbar);
                println!("  Active skills: current={:?} promote={:?} evict={:?}", report.skills.current_active_skills, report.skills.promote_skills, report.skills.evict_skills);
                if let Some(pid) = &queued_proposal_id {
                    println!("Queued human-approval proposal `{}` in Web Console.", pid);
                }
                if applied_changed {
                    println!(
                        "Applied working-set optimization (snapshot: {:?}).",
                        applied_snapshot
                    );
                } else if apply {
                    println!("Working-set already matches recommendation; no changes applied.");
                }
            }
        }
        Commands::Migrate { dry_run } => {
            let raw = std::fs::read_to_string(&manifest_path)
                .with_context(|| format!("failed to read {}", manifest_path.display()))?;
            let legacy_keys = EnvManifest::detect_legacy_keys(&raw);
            let manifest = EnvManifest::parse_str(&raw)?;
            let migrated = manifest.to_v1_toml_string()?;
            if dry_run {
                if cli.json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "dry_run": true,
                            "legacy_keys": legacy_keys,
                            "migrated_toml": migrated,
                        }))?
                    );
                } else {
                    println!(
                        "Dry run: detected {} legacy key(s): {:?}",
                        legacy_keys.len(),
                        legacy_keys
                    );
                    println!("{}", migrated);
                }
            } else {
                let backup_path = manifest_path.with_extension("toml.pre-v1.bak");
                std::fs::write(&backup_path, &raw)?;
                plinth_core::atomic_write_bytes(&manifest_path, migrated.as_bytes())?;
                if cli.json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "migrated": true,
                            "legacy_keys": legacy_keys,
                            "backup_path": backup_path.display().to_string(),
                        }))?
                    );
                } else {
                    println!(
                        "Migrated {} to v1.0 schema (backup: {}).",
                        manifest_path.display(),
                        backup_path.display()
                    );
                }
            }
        }
    }

    Ok(())
}
