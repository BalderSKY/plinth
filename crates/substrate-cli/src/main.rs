use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use std::io::Read;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use substrate_adapters::{
    check_mcp_health, clean_stale_pid_file, compile_targets, evaluate_hook_stdin,
    export_claude_mcp_json, export_portable_bundle, generate_lockfile,
    generate_pretooluse_snippet, import_local_manifest, import_portable_bundle, inspect_magpie,
    lint_hooks, project_workspace_files, render_codeowners, render_env_template, render_shell_hook,
    render_systemd_user_unit, run_audit, run_doctor, scan_skills, verify_lockfile, DaemonPidFile,
    PortableBundle, ProjectionEngine, SubstrateLockfile,
};
use substrate_core::{EnvManifest, ResourceClass};
use substrate_guard::{exec_in_ro_sandbox, start_drift_guard};
use substrate_server::{run_server, AppState};

#[derive(Parser)]
#[command(
    name = "substrate",
    version,
    about = "Immutable Agent Environment Control Plane (CLI + Daemon + Web Console)"
)]
struct Cli {
    /// Override home directory (useful for isolated testing)
    #[arg(long, env = "SUBSTRATE_HOME")]
    home: Option<PathBuf>,

    /// Override substrate data directory (default: ~/.substrate)
    #[arg(long, env = "SUBSTRATE_DATA_DIR")]
    data_dir: Option<PathBuf>,

    /// Output JSON instead of human-readable tables
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Initialize ~/.substrate/env.toml (optionally importing local harness configs)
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
    },
    /// Alias for `daemon`
    Web {
        #[arg(long, default_value = "127.0.0.1:4242")]
        addr: SocketAddr,
        #[arg(long)]
        auto_port: bool,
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
    /// Project workspace-scoped .mcp.json, AGENTS.md, and CLAUDE.md
    Workspace {
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// Execute a command inside an unprivileged RO bind-mount sandbox (unshare -r -m)
    Exec {
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        cmd: Vec<String>,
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
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .context("HOME environment variable not set")
}

fn resolve_data_dir(cli: &Cli, home: &std::path::Path) -> PathBuf {
    cli.data_dir
        .clone()
        .unwrap_or_else(|| home.join(".substrate"))
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "substrate=info".into()),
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
                    "Initialized Substrate at {}\n  MCP servers: {} | Rules: {} | Hooks: {}",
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
                    "Substrate Status (profile: {}) — {}/{} intact, {} drifted",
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
                    "Substrate Doctor: {} (wsl2={})",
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
                .unwrap_or_else(|_| "substrate".into());
            if kind == "systemd" {
                print!("{}", render_systemd_user_unit(&exe, &addr));
            } else {
                print!("{}", render_shell_hook(&exe));
            }
        }
        Commands::Daemon { addr, auto_port } | Commands::Web { addr, auto_port } => {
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
            let res = run_server(addr, auto_port, state).await;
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
                    "[substrate-guardrail:{}] {}",
                    verdict.rule.as_deref().unwrap_or("blocked"),
                    verdict.reason.as_deref().unwrap_or("blocked by policy")
                );
                std::process::exit(verdict.exit_code);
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
                    .unwrap_or_else(|_| "substrate".into());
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
                    manifest.active_profile = name.clone();
                    manifest.save(&manifest_path)?;
                    let engine = ProjectionEngine::new(home, &data_dir)?;
                    let r = engine.apply(&manifest, "profile_use")?;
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
                let lock: SubstrateLockfile = toml::from_str(&std::fs::read_to_string(&file)?)?;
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
        Commands::Workspace { dir } => {
            let manifest = EnvManifest::load(&manifest_path)?;
            let target = dir.unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| home.clone()));
            let rep = project_workspace_files(&home, &target, &manifest)?;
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
    }

    Ok(())
}
