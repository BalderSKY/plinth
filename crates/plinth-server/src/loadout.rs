use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use plinth_adapters::{
    check_mcp_health, scan_skills, HealthStatus, McpServerHealth, ProjectionEngine, SkillsReport,
};
use plinth_core::{
    AgentApiSpec, AuditEvent, EnvManifest, GatewaySpec, McpServerSpec, McpTransport, StatusReport,
};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WeightTier {
    Light,
    Medium,
    Overloaded,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum StatusEffect {
    Sealed,
    Corrupted,
    Drifted,
    Locked,
    MissingBinary,
    MissingEnv,
    Warning,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoadoutWeight {
    pub used_tokens: usize,
    pub max_tokens: usize,
    pub pct: u8,
    pub tier: WeightTier,
    pub active_mcp_count: usize,
    pub total_mcp_count: usize,
    pub active_skill_count: usize,
    pub total_skill_count: usize,
    pub estimated_tools: usize,
    pub max_tools_warn: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChassisModule {
    pub id: String,
    pub name: String,
    pub detail: String,
    pub locked: bool,
    pub active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HarnessSlot {
    pub harness: String,
    pub intact_count: usize,
    pub managed_count: usize,
    pub drifted_count: usize,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WeaponItem {
    pub name: String,
    pub equipped: bool,
    pub in_active_profile: bool,
    pub transport: String,
    pub endpoint: String,
    pub harnesses: Vec<String>,
    pub est_tokens: usize,
    pub est_tools: usize,
    pub locked: bool,
    pub status_effects: Vec<StatusEffect>,
    pub seal_detail: Option<String>,
    pub health_status: String,
    pub issues: Vec<String>,
    pub enabled_tools: Vec<String>,
    pub disabled_tools: Vec<String>,
    pub args: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillChip {
    pub name: String,
    pub equipped: bool,
    pub est_tokens: usize,
    pub status_effects: Vec<StatusEffect>,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileSet {
    pub name: String,
    pub active: bool,
    pub description: String,
    pub mcp_count: usize,
    pub est_tokens: usize,
    pub delta_tokens: i64,
    pub mcps: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoadoutSlots {
    pub chassis: Vec<ChassisModule>,
    pub harnesses: Vec<HarnessSlot>,
    pub weapons: Vec<WeaponItem>,
    pub chips: Vec<SkillChip>,
    pub sets: Vec<ProfileSet>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoadoutView {
    pub active_profile: String,
    pub agent_api: AgentApiSpec,
    pub gateway: GatewaySpec,
    pub weight: LoadoutWeight,
    pub slots: LoadoutSlots,
    pub recent_activity: Vec<AuditEvent>,
    pub latest_snapshot_id: Option<String>,
}

fn push_effect(effects: &mut Vec<StatusEffect>, effect: StatusEffect) {
    if !effects.contains(&effect) {
        effects.push(effect);
    }
}

fn find_non_all_profile_arg(args: &[String]) -> Option<String> {
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--profile" {
            if let Some(next) = args.get(i + 1) {
                if next != "all" {
                    return Some(next.clone());
                }
            }
            i += 2;
            continue;
        }
        if let Some(val) = arg.strip_prefix("--profile=") {
            if val != "all" {
                return Some(val.to_string());
            }
        }
        i += 1;
    }
    None
}

pub fn detect_seal_detail(spec: &McpServerSpec) -> Option<String> {
    let mut reasons = Vec::new();
    if !spec.enabled_tools.is_empty() {
        reasons.push(format!(
            "enabled_tools restricted to [{}]",
            spec.enabled_tools.join(", ")
        ));
    }
    if !spec.disabled_tools.is_empty() {
        reasons.push(format!(
            "disabled_tools blocks [{}]",
            spec.disabled_tools.join(", ")
        ));
    }
    if spec.args.iter().any(|a| a == "--graph-only") {
        reasons.push("arg `--graph-only` limits full toolset".into());
    }
    if let Some(prof) = find_non_all_profile_arg(&spec.args) {
        reasons.push(format!("arg `--profile {}` restricts capabilities", prof));
    }
    if reasons.is_empty() {
        None
    } else {
        Some(reasons.join("; "))
    }
}

/// Remove capability seals from an MCP server spec; returns true if anything changed.
pub fn unseal_mcp_spec(spec: &mut McpServerSpec) -> bool {
    let mut changed = false;
    if !spec.enabled_tools.is_empty() {
        spec.enabled_tools.clear();
        changed = true;
    }
    if !spec.disabled_tools.is_empty() {
        spec.disabled_tools.clear();
        changed = true;
    }

    let mut new_args = Vec::with_capacity(spec.args.len());
    let mut i = 0;
    while i < spec.args.len() {
        let arg = &spec.args[i];
        if arg == "--graph-only" {
            changed = true;
            i += 1;
            continue;
        }
        if arg == "--profile" {
            new_args.push("--profile".into());
            if let Some(next) = spec.args.get(i + 1) {
                if next != "all" {
                    changed = true;
                }
                new_args.push("all".into());
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if let Some(val) = arg.strip_prefix("--profile=") {
            if val != "all" {
                changed = true;
                new_args.push("--profile=all".into());
            } else {
                new_args.push(arg.clone());
            }
            i += 1;
            continue;
        }
        new_args.push(arg.clone());
        i += 1;
    }
    if changed {
        spec.args = new_args;
    }
    changed
}

fn estimate_weapon_cost(name: &str, spec: &McpServerSpec) -> (usize, usize) {
    let (base_tokens, base_tools) = match spec.inferred_transport() {
        McpTransport::Stdio => {
            if name == "plinth" {
                (450, 10)
            } else {
                (450, 12)
            }
        }
        McpTransport::Http | McpTransport::Sse => (350, 6),
    };

    if !spec.enabled_tools.is_empty() {
        let tools = spec.enabled_tools.len().max(1);
        return (tools * 45 + 60, tools);
    }

    let is_profile_restricted = spec.args.iter().any(|a| a == "--graph-only")
        || find_non_all_profile_arg(&spec.args).is_some();
    if is_profile_restricted {
        let tools = (base_tools / 2).max(1);
        return (tools * 45, tools);
    }

    if !spec.disabled_tools.is_empty() {
        let tools = base_tools.saturating_sub(spec.disabled_tools.len()).max(1);
        return ((tools * 45).max(90), tools);
    }

    (base_tokens, base_tools)
}

fn compute_rules_tokens(manifest: &EnvManifest) -> usize {
    let bytes: usize = manifest.rules.values().map(|r| r.content.len()).sum();
    if bytes == 0 {
        0
    } else {
        (bytes + 3) / 4
    }
}

pub fn classify_weight_tier(
    used_tokens: usize,
    max_tokens: usize,
    estimated_tools: usize,
    max_tools_warn: usize,
) -> (u8, WeightTier) {
    let pct = if max_tokens == 0 {
        if used_tokens > 0 {
            100
        } else {
            0
        }
    } else {
        ((used_tokens as u128 * 100) / max_tokens as u128).min(100) as u8
    };

    let over_75 = if max_tokens == 0 {
        used_tokens > 0
    } else {
        (used_tokens as u128 * 100) > (max_tokens as u128 * 75)
    };

    let tier = if over_75 || estimated_tools > max_tools_warn {
        WeightTier::Overloaded
    } else if pct >= 40 {
        WeightTier::Medium
    } else {
        WeightTier::Light
    };

    (pct, tier)
}

fn build_chassis(
    manifest: &EnvManifest,
    engine: &ProjectionEngine,
    guard_running: bool,
) -> Vec<ChassisModule> {
    let store_dir = engine.store.root();
    let (cas_active, cas_detail) = if store_dir.exists() {
        let mode = fs::metadata(store_dir)
            .map(|m| m.permissions().mode() & 0o777)
            .unwrap_or(0);
        (
            mode == 0o555,
            format!("{} mode=0o{:o} (0o444 blobs)", store_dir.display(), mode),
        )
    } else {
        (false, "CAS store not initialized".into())
    };

    let data_dir = store_dir.parent();
    let db_path = data_dir.map(|d| d.join("state.db"));
    let sqlite_active = db_path.as_ref().map(|p| p.exists()).unwrap_or(false)
        && engine.db.list_snapshots(1).is_ok();
    let sqlite_detail = match db_path {
        Some(p) if sqlite_active => format!("WAL active at {}", p.display()),
        Some(p) => format!("Pending init at {}", p.display()),
        None => "SQLite state active (WAL)".into(),
    };

    let armed_rules = [
        manifest.guardrails.block_self_modification,
        manifest.guardrails.block_destructive_fs,
        manifest.guardrails.block_force_push,
        manifest.guardrails.block_secret_exfil,
    ]
    .into_iter()
    .filter(|&b| b)
    .count();
    let guardrails_active = armed_rules > 0;
    let guardrails_detail = format!(
        "{}/4 core exit-2 policies armed ({} extra paths)",
        armed_rules,
        manifest.guardrails.extra_protected_paths.len()
    );

    let drift_detail = if guard_running {
        format!(
            "Live ({:?}, debounce={}ms)",
            manifest.drift.mode, manifest.drift.debounce_ms
        )
    } else {
        format!("Paused ({:?})", manifest.drift.mode)
    };

    vec![
        ChassisModule {
            id: "cas_store".into(),
            name: "CAS Store (0555/0444)".into(),
            detail: cas_detail,
            locked: true,
            active: cas_active,
        },
        ChassisModule {
            id: "sqlite_wal".into(),
            name: "SQLite WAL".into(),
            detail: sqlite_detail,
            locked: true,
            active: sqlite_active,
        },
        ChassisModule {
            id: "guardrails".into(),
            name: "Exit-2 Guardrails".into(),
            detail: guardrails_detail,
            locked: true,
            active: guardrails_active,
        },
        ChassisModule {
            id: "drift_guard".into(),
            name: "Drift Guard".into(),
            detail: drift_detail,
            locked: true,
            active: guard_running,
        },
    ]
}

fn is_mcp_target_path(path: &Path) -> bool {
    let s = path.to_string_lossy();
    s.ends_with(".claude.json")
        || s.ends_with(".codex/config.toml")
        || s.ends_with("mcp_config.json")
        || s.ends_with("mcp.json")
}

fn build_harnesses(status: &StatusReport) -> (Vec<HarnessSlot>, HashSet<String>) {
    let canonical = ["claude", "codex", "antigravity", "pi", "omp"];
    let mut by_name: BTreeMap<String, (usize, usize, usize)> = BTreeMap::new();
    let mut drifted_mcp_harnesses = HashSet::new();

    for h in canonical {
        by_name.insert(h.to_string(), (0, 0, 0));
    }

    for hs in &status.harnesses {
        by_name.insert(
            hs.harness.clone(),
            (hs.intact_count, hs.managed_count, hs.drifted_count),
        );
        if hs
            .targets
            .iter()
            .any(|t| !t.intact && is_mcp_target_path(&t.target_path))
        {
            drifted_mcp_harnesses.insert(hs.harness.clone());
        }
    }

    let mut slots = Vec::new();
    let mut seen = HashSet::new();
    for h in canonical {
        if let Some(&(intact_count, managed_count, drifted_count)) = by_name.get(h) {
            seen.insert(h.to_string());
            slots.push(make_harness_slot(
                h.to_string(),
                intact_count,
                managed_count,
                drifted_count,
            ));
        }
    }
    for (h, (intact_count, managed_count, drifted_count)) in by_name {
        if seen.insert(h.clone()) {
            slots.push(make_harness_slot(
                h,
                intact_count,
                managed_count,
                drifted_count,
            ));
        }
    }

    (slots, drifted_mcp_harnesses)
}

fn make_harness_slot(
    harness: String,
    intact_count: usize,
    managed_count: usize,
    drifted_count: usize,
) -> HarnessSlot {
    let status = if drifted_count > 0 {
        "drifted"
    } else if managed_count > 0 {
        "online"
    } else {
        "idle"
    }
    .to_string();

    HarnessSlot {
        harness,
        intact_count,
        managed_count,
        drifted_count,
        status,
    }
}

fn is_missing_binary_issue(issue_lower: &str) -> bool {
    issue_lower.contains("not found in path")
        || issue_lower.contains("not executable")
        || issue_lower.contains("failed to spawn")
        || (issue_lower.contains("spawn enoent") && !issue_lower.contains("bare relative command"))
}

fn health_status_str(status: HealthStatus) -> &'static str {
    match status {
        HealthStatus::Healthy => "healthy",
        HealthStatus::Degraded => "degraded",
        HealthStatus::Unhealthy => "unhealthy",
        HealthStatus::Disabled => "disabled",
    }
}

fn build_weapons(
    manifest: &EnvManifest,
    resolved: &EnvManifest,
    health_map: &BTreeMap<String, &McpServerHealth>,
    drifted_mcp_harnesses: &HashSet<String>,
) -> Vec<WeaponItem> {
    let validation = manifest.validate();
    let mut validation_warnings: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for iss in validation.issues {
        if let Some(rest) = iss.path.strip_prefix("mcp_servers.") {
            let srv = rest.split('.').next().unwrap_or(rest).to_string();
            validation_warnings.entry(srv).or_default().push(iss.message);
        }
    }

    let mut weapons = Vec::with_capacity(manifest.mcp_servers.len());
    for (name, spec) in &manifest.mcp_servers {
        let in_active_profile = resolved.mcp_servers.contains_key(name);
        let equipped = in_active_profile && spec.enabled;
        let locked = manifest.agent_api.protected_mcps.iter().any(|p| p == name);
        let seal_detail = detect_seal_detail(spec);
        let (est_tokens, est_tools) = estimate_weapon_cost(name, spec);

        let transport = match spec.inferred_transport() {
            McpTransport::Stdio => "stdio",
            McpTransport::Http => "http",
            McpTransport::Sse => "sse",
        }
        .to_string();

        let endpoint = spec
            .url
            .clone()
            .or_else(|| spec.command.clone())
            .unwrap_or_default();

        let mut status_effects = Vec::new();
        if seal_detail.is_some() {
            push_effect(&mut status_effects, StatusEffect::Sealed);
        }
        if locked {
            push_effect(&mut status_effects, StatusEffect::Locked);
        }

        let (health_status, mut issues) = match health_map.get(name) {
            Some(h) => {
                let mut has_missing_env = !h.missing_env_vars.is_empty();
                let mut has_other_warning = false;

                if h.stdout_polluted || h.status == HealthStatus::Unhealthy {
                    push_effect(&mut status_effects, StatusEffect::Corrupted);
                }
                for iss in &h.issues {
                    let low = iss.to_lowercase();
                    if low.contains("stdout") || low.contains("pollut") {
                        push_effect(&mut status_effects, StatusEffect::Corrupted);
                    } else if is_missing_binary_issue(&low) {
                        push_effect(&mut status_effects, StatusEffect::MissingBinary);
                    } else if low.contains("missing required env") {
                        has_missing_env = true;
                    } else {
                        has_other_warning = true;
                    }
                }
                if has_missing_env {
                    push_effect(&mut status_effects, StatusEffect::MissingEnv);
                }
                if h.status == HealthStatus::Degraded && has_other_warning {
                    push_effect(&mut status_effects, StatusEffect::Warning);
                }

                (health_status_str(h.status).to_string(), h.issues.clone())
            }
            None => ("disabled".to_string(), Vec::new()),
        };

        if let Some(vw) = validation_warnings.get(name) {
            for msg in vw {
                if !issues.contains(msg) {
                    issues.push(msg.clone());
                }
            }
            if equipped && !vw.is_empty() {
                push_effect(&mut status_effects, StatusEffect::Warning);
            }
        }

        if equipped
            && spec
                .harnesses
                .iter()
                .any(|h| h == "*" || drifted_mcp_harnesses.contains(h))
        {
            push_effect(&mut status_effects, StatusEffect::Drifted);
        }

        weapons.push(WeaponItem {
            name: name.clone(),
            equipped,
            in_active_profile,
            transport,
            endpoint,
            harnesses: spec.harnesses.clone(),
            est_tokens,
            est_tools,
            locked,
            status_effects,
            seal_detail,
            health_status,
            issues,
            enabled_tools: spec.enabled_tools.clone(),
            disabled_tools: spec.disabled_tools.clone(),
            args: spec.args.clone(),
        });
    }

    weapons
}

fn build_chips(skills_report: &SkillsReport) -> Vec<SkillChip> {
    let dup_names: HashSet<&str> = skills_report
        .duplicates
        .iter()
        .map(|d| d.skill_name.as_str())
        .collect();
    let overlap_names: HashSet<&str> = skills_report
        .overlaps
        .iter()
        .flat_map(|o| [o.skill_a.as_str(), o.skill_b.as_str()])
        .collect();

    skills_report
        .skills
        .iter()
        .map(|sk| {
            let mut status_effects = Vec::new();
            if !sk.security_flags.is_empty() {
                push_effect(&mut status_effects, StatusEffect::Corrupted);
            }
            if !sk.warnings.is_empty()
                || !sk.frontmatter_valid
                || dup_names.contains(sk.name.as_str())
                || overlap_names.contains(sk.name.as_str())
            {
                push_effect(&mut status_effects, StatusEffect::Warning);
            }
            SkillChip {
                name: sk.name.clone(),
                equipped: sk.enabled,
                est_tokens: sk.estimated_frontmatter_tokens,
                status_effects,
                path: sk.path.to_string_lossy().to_string(),
            }
        })
        .collect()
}

fn build_profile_sets(
    manifest: &EnvManifest,
    skills_report: &SkillsReport,
    active_tokens: usize,
) -> Vec<ProfileSet> {
    manifest
        .profiles
        .iter()
        .map(|(name, spec)| {
            let res = manifest.resolved(Some(name));
            let mcps: Vec<String> = res
                .mcp_servers
                .iter()
                .filter(|(_, s)| s.enabled)
                .map(|(k, _)| k.clone())
                .collect();
            let mcp_tokens: usize = res
                .mcp_servers
                .iter()
                .filter(|(_, s)| s.enabled)
                .map(|(k, s)| estimate_weapon_cost(k, s).0)
                .sum();
            let skill_tokens: usize = skills_report
                .skills
                .iter()
                .filter(|sk| res.skills.is_skill_enabled(&sk.name))
                .map(|sk| sk.estimated_frontmatter_tokens)
                .sum();
            let est_tokens = mcp_tokens + skill_tokens + compute_rules_tokens(&res);
            let delta_tokens = (est_tokens as i64) - (active_tokens as i64);

            ProfileSet {
                name: name.clone(),
                active: name == &manifest.active_profile,
                description: spec.description.clone().unwrap_or_default(),
                mcp_count: mcps.len(),
                est_tokens,
                delta_tokens,
                mcps,
            }
        })
        .collect()
}

pub fn build_loadout_view(
    home: &Path,
    manifest: &EnvManifest,
    engine: &ProjectionEngine,
    guard_running: bool,
    probe: bool,
) -> Result<LoadoutView> {
    let resolved = manifest.resolved(None);
    let status_report = engine.status(manifest)?;
    let health_report = check_mcp_health(manifest, probe, 2000);
    let health_map: BTreeMap<String, &McpServerHealth> = health_report
        .servers
        .iter()
        .map(|s| (s.name.clone(), s))
        .collect();
    let skills_report = scan_skills(home, manifest);

    let chassis = build_chassis(manifest, engine, guard_running);
    let (harnesses, drifted_mcp_harnesses) = build_harnesses(&status_report);
    let weapons = build_weapons(manifest, &resolved, &health_map, &drifted_mcp_harnesses);
    let chips = build_chips(&skills_report);

    let active_mcp_count = weapons.iter().filter(|w| w.equipped).count();
    let total_mcp_count = weapons.len();
    let active_skill_count = skills_report.total_enabled;
    let total_skill_count = skills_report.total_installed;
    let estimated_tools: usize = weapons
        .iter()
        .filter(|w| w.equipped)
        .map(|w| w.est_tools)
        .sum();
    let mcp_tokens: usize = weapons
        .iter()
        .filter(|w| w.equipped)
        .map(|w| w.est_tokens)
        .sum();
    let skill_tokens: usize = chips
        .iter()
        .filter(|c| c.equipped)
        .map(|c| c.est_tokens)
        .sum();
    let used_tokens = mcp_tokens + skill_tokens + compute_rules_tokens(&resolved);
    let max_tokens = manifest.max_startup_tokens;
    let max_tools_warn = manifest.max_mcp_tools_warn;
    let (pct, tier) =
        classify_weight_tier(used_tokens, max_tokens, estimated_tools, max_tools_warn);

    let weight = LoadoutWeight {
        used_tokens,
        max_tokens,
        pct,
        tier,
        active_mcp_count,
        total_mcp_count,
        active_skill_count,
        total_skill_count,
        estimated_tools,
        max_tools_warn,
    };

    let sets = build_profile_sets(manifest, &skills_report, used_tokens);
    let recent_activity = engine.db.list_audit_events(25)?;
    let latest_snapshot_id = engine.db.latest_snapshot_id()?;

    Ok(LoadoutView {
        active_profile: manifest.active_profile.clone(),
        agent_api: manifest.agent_api.clone(),
        gateway: manifest.gateway.clone(),
        weight,
        slots: LoadoutSlots {
            chassis,
            harnesses,
            weapons,
            chips,
            sets,
        },
        recent_activity,
        latest_snapshot_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_spec() -> McpServerSpec {
        McpServerSpec {
            enabled: true,
            transport: None,
            command: Some("codegraph-mcp".into()),
            args: vec![],
            cwd: None,
            url: None,
            headers: BTreeMap::new(),
            timeout_secs: None,
            env: BTreeMap::new(),
            env_vars: vec![],
            enabled_tools: vec![],
            disabled_tools: vec![],
            harnesses: vec!["claude".into()],
        }
    }

    #[test]
    fn weight_tier_thresholds() {
        assert_eq!(classify_weight_tier(3999, 10000, 10, 100), (39, WeightTier::Light));
        assert_eq!(classify_weight_tier(4000, 10000, 10, 100), (40, WeightTier::Medium));
        assert_eq!(classify_weight_tier(7500, 10000, 10, 100), (75, WeightTier::Medium));
        assert_eq!(classify_weight_tier(7600, 10000, 10, 100), (76, WeightTier::Overloaded));
        assert_eq!(classify_weight_tier(1000, 10000, 101, 100), (10, WeightTier::Overloaded));
        assert_eq!(classify_weight_tier(500, 0, 1, 100), (100, WeightTier::Overloaded));
    }

    #[test]
    fn detect_and_unseal_mcp_spec() {
        let mut spec = sample_spec();
        spec.args = vec![
            "--profile".into(),
            "graph".into(),
            "--graph-only".into(),
            "--workspace".into(),
            "/tmp/repo".into(),
        ];
        spec.enabled_tools = vec!["codegraph_symbol_search".into()];
        spec.disabled_tools = vec!["codegraph_reindex_workspace".into()];

        let detail = detect_seal_detail(&spec).expect("should detect seals");
        assert!(detail.contains("enabled_tools"));
        assert!(detail.contains("disabled_tools"));
        assert!(detail.contains("--graph-only"));
        assert!(detail.contains("--profile graph"));

        assert!(unseal_mcp_spec(&mut spec));
        assert!(spec.enabled_tools.is_empty());
        assert!(spec.disabled_tools.is_empty());
        assert_eq!(spec.args, vec!["--profile", "all", "--workspace", "/tmp/repo"]);
        assert!(detect_seal_detail(&spec).is_none());
        assert!(!unseal_mcp_spec(&mut spec));
    }
}
