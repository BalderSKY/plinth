use crate::loadout::{
    build_loadout_view, unseal_mcp_spec, ChassisModule, SkillChip, StatusEffect as LoadoutStatusEffect,
    WeaponItem, WeightTier,
};
use crate::{
    app_data_dir, check_write_auth, sync_manifest_from_disk, sync_manifest_locked,
    unix_secs_to_rfc3339, AppState,
};
use anyhow::Result;
use axum::body::Bytes;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use plinth_adapters::{
    apply_business_blueprint, assess_supply_chain, bootstrap_workspace, build_market_catalog,
    find_aoci_binary, inspect_pstack_global, install_market_item, list_and_discover_workspaces,
    run_audit, run_doctor, run_workspace_aoci_action, scan_skills, slugify_workspace_id,
    sync_pstack_global, validate_market_source_spec, BusinessDomain, CheckStatus, MarketItem,
    MarketItemKind, OwnershipState, PstackGlobalStatus, SkillEntry, SkillsReport,
    WorkspaceBootstrapOpts, WorkspaceInspection,
};
use plinth_core::{
    expand_home, extract_env_refs, AgentApiMode, AuditEvent, DriftMode, EnvManifest,
    MarketSourceKind, MarketSourceSpec, McpServerSpec, McpTransport, Severity, WorkspaceRule,
};

static ATOMIC_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case")]
pub enum EquipmentKind {
    Mcp,
    Skill,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EquipmentOwnership {
    Remote,
    Stashed,
    Equipped,
    Leased,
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
    Unpinned,
    Warning,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SourceStatusCode {
    Builtin,
    Online,
    Cached,
    Local,
    Error,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HealthStatusCode {
    Healthy,
    Degraded,
    Unhealthy,
    Disabled,
    Unprobed,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HarnessSlotStatus {
    Online,
    Drifted,
    Idle,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SetOrigin {
    Profile,
    Blueprint,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EquipmentAction {
    Equip,
    Stash,
    Unseal,
    ToggleHotbar,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GatewayConfig {
    pub enabled: bool,
    pub hotbar: Vec<String>,
    pub default_lease_ttl_secs: u64,
    pub binary_path: Option<String>,
    pub prefix_stable_mode: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentApiPolicy {
    pub enabled: bool,
    pub mode: AgentApiMode,
    pub protected_mcps: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuardSummary {
    pub running: bool,
    pub paused: bool,
    pub paused_until: Option<String>,
    pub mode: DriftMode,
    pub open_breakers: Vec<String>,
    pub total_heals: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WeightSummary {
    pub used_tokens: usize,
    pub max_tokens: usize,
    pub pct: u8,
    pub tier: WeightTier,
    pub equipped_mcps: usize,
    pub stashed_mcps: usize,
    pub equipped_skills: usize,
    pub stashed_skills: usize,
    pub estimated_tools: usize,
    pub max_tools_warn: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HarnessSlot {
    pub harness: String,
    pub intact_count: usize,
    pub managed_count: usize,
    pub drifted_count: usize,
    pub status: HarnessSlotStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EquipmentWeight {
    pub tokens: usize,
    pub tools: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SupplyChainInfo {
    pub pinned: bool,
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Equipment {
    pub id: String,
    pub name: String,
    pub kind: EquipmentKind,
    pub domain: BusinessDomain,
    pub summary: String,
    pub ownership: EquipmentOwnership,
    pub source_id: String,
    pub source_name: String,
    pub weight: EquipmentWeight,
    pub effects: Vec<StatusEffect>,
    pub seal_detail: Option<String>,
    pub supply_chain: SupplyChainInfo,
    pub hotbar: bool,
    pub locked: bool,
    pub transport: Option<McpTransport>,
    pub endpoint: Option<String>,
    pub args: Vec<String>,
    pub env_vars: Vec<String>,
    pub harnesses: Vec<String>,
    pub health_status: HealthStatusCode,
    pub issues: Vec<String>,
    pub tags: Vec<String>,
    pub path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoadoutSet {
    pub id: String,
    pub name: String,
    pub origin: SetOrigin,
    pub domain: Option<BusinessDomain>,
    pub summary: String,
    pub active: bool,
    pub mcps: Vec<String>,
    pub skills: Vec<String>,
    pub est_tokens: usize,
    pub delta_tokens: i64,
    pub match_pct: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceEntry {
    pub id: String,
    pub name: String,
    pub kind: MarketSourceKind,
    pub url: String,
    pub enabled: bool,
    pub item_count: usize,
    pub status: SourceStatusCode,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ApiErrorCode {
    RevisionConflict,
    UnpinnedConfirmRequired,
    LockedEquipment,
    ValidationFailed,
    NotFound,
    BadRequest,
    Forbidden,
    InternalError,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LeaseEntry {
    pub id: String,
    pub equipment_id: String,
    pub agent: String,
    pub reason: String,
    pub pin_hotbar: bool,
    pub scope: String,
    pub created_at: String,
    pub expires_at: String,
    pub ttl_remaining_secs: u64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProposalStatus {
    Pending,
    Approved,
    Rejected,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProposalEntry {
    pub id: String,
    pub agent: String,
    pub action: String,
    pub target_id: String,
    pub summary: String,
    pub delta_tokens: i64,
    pub status: ProposalStatus,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkbenchState {
    pub version: u8,
    pub revision: String,
    pub active_set_id: String,
    pub gateway: GatewayConfig,
    pub agent_api: AgentApiPolicy,
    pub guard: GuardSummary,
    pub weight: WeightSummary,
    pub chassis: Vec<ChassisModule>,
    pub harnesses: Vec<HarnessSlot>,
    pub equipment: Vec<Equipment>,
    pub sets: Vec<LoadoutSet>,
    pub sources: Vec<SourceEntry>,
    pub leases: Vec<LeaseEntry>,
    pub proposals: Vec<ProposalEntry>,
    pub recent_events: Vec<AuditEvent>,
    pub latest_snapshot_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GenerationSummary {
    pub id: String,
    pub created_at: String,
    pub reason: String,
    pub manifest_hash: String,
    pub has_manifest_toml: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GenerationDiffEntry {
    pub target_path: String,
    pub status: String,
    pub snapshot_sha: Option<String>,
    pub current_sha: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DoctorCheck {
    pub name: String,
    pub status: String,
    pub detail: String,
    pub fix_hint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DoctorReport {
    pub healthy: bool,
    pub checks: Vec<DoctorCheck>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditFinding {
    pub severity: String,
    pub category: String,
    pub title: String,
    pub detail: String,
    pub path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditReport {
    pub findings: Vec<AuditFinding>,
    pub total_startup_tokens: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticsState {
    pub generations: Vec<GenerationSummary>,
    pub doctor: DoctorReport,
    pub audit: AuditReport,
    pub manifest_toml: String,
    pub kv_cache_prefix_stable: bool,
    pub working_set: plinth_core::WorkingSetReport,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommandResponse {
    pub ok: bool,
    pub command: String,
    pub message: String,
    pub snapshot_id: Option<String>,
    pub workbench: WorkbenchState,
}

#[derive(Debug, Deserialize)]
pub struct EquipmentCommandReq {
    pub action: EquipmentAction,
    #[serde(default)]
    pub allow_unpinned: Option<bool>,
    #[serde(default)]
    pub harnesses: Option<Vec<String>>,
    #[serde(default)]
    pub expected_revision: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
pub struct SetApplyReq {
    #[serde(default)]
    pub expected_revision: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct GatewayCommandReq {
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub hotbar: Option<Vec<String>>,
    #[serde(default)]
    pub default_lease_ttl_secs: Option<u64>,
    #[serde(default)]
    pub expected_revision: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct SourceUpsertReq {
    pub id: String,
    pub name: String,
    pub kind: MarketSourceKind,
    pub url: String,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub expected_revision: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct RollbackReq {
    #[serde(default)]
    pub snapshot_id: Option<String>,
    #[serde(default)]
    pub dry_run: Option<bool>,
    #[serde(default)]
    pub expected_revision: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct GcReq {
    #[serde(default)]
    pub keep_snapshots: Option<usize>,
    #[serde(default)]
    pub dry_run: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct ManifestTomlReq {
    pub toml: String,
    #[serde(default)]
    pub apply: Option<bool>,
    #[serde(default)]
    pub expected_revision: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
pub struct GuardActionReq {
    #[serde(default)]
    pub duration_secs: Option<u64>,
}

#[derive(Debug, Deserialize, Default)]
pub struct WorkbenchQuery {
    #[serde(default)]
    pub probe: bool,
    #[serde(default)]
    pub refresh: bool,
}

fn push_effect(effects: &mut Vec<StatusEffect>, effect: StatusEffect) {
    if !effects.contains(&effect) {
        effects.push(effect);
    }
}

fn map_loadout_effect(effect: LoadoutStatusEffect) -> StatusEffect {
    match effect {
        LoadoutStatusEffect::Sealed => StatusEffect::Sealed,
        LoadoutStatusEffect::Corrupted => StatusEffect::Corrupted,
        LoadoutStatusEffect::Drifted => StatusEffect::Drifted,
        LoadoutStatusEffect::Locked => StatusEffect::Locked,
        LoadoutStatusEffect::MissingBinary => StatusEffect::MissingBinary,
        LoadoutStatusEffect::MissingEnv => StatusEffect::MissingEnv,
        LoadoutStatusEffect::Warning => StatusEffect::Warning,
    }
}

fn map_ownership(ownership: OwnershipState) -> EquipmentOwnership {
    match ownership {
        OwnershipState::NotOwned => EquipmentOwnership::Remote,
        OwnershipState::InWarehouse => EquipmentOwnership::Stashed,
        OwnershipState::Equipped => EquipmentOwnership::Equipped,
    }
}

fn parse_transport(raw: Option<&str>) -> Option<McpTransport> {
    match raw.map(str::trim) {
        Some("stdio") => Some(McpTransport::Stdio),
        Some("http") => Some(McpTransport::Http),
        Some("sse") => Some(McpTransport::Sse),
        _ => None,
    }
}

fn parse_health_status(raw: &str) -> HealthStatusCode {
    match raw {
        "healthy" => HealthStatusCode::Healthy,
        "degraded" => HealthStatusCode::Degraded,
        "unhealthy" => HealthStatusCode::Unhealthy,
        "disabled" => HealthStatusCode::Disabled,
        _ => HealthStatusCode::Unprobed,
    }
}

fn parse_source_status(raw: &str) -> SourceStatusCode {
    match raw {
        "builtin" => SourceStatusCode::Builtin,
        "online" => SourceStatusCode::Online,
        "cached" => SourceStatusCode::Cached,
        "local" => SourceStatusCode::Local,
        _ => SourceStatusCode::Error,
    }
}

fn collect_spec_env_vars(spec: &McpServerSpec) -> Vec<String> {
    let mut out = Vec::new();
    let mut push = |name: String| {
        if !name.is_empty() && !out.contains(&name) {
            out.push(name);
        }
    };
    for v in &spec.env_vars {
        push(v.clone());
    }
    for (k, v) in &spec.env {
        let refs = extract_env_refs(v);
        if refs.is_empty() {
            push(k.clone());
        } else {
            for r in refs {
                push(r);
            }
        }
    }
    for v in spec.headers.values() {
        for r in extract_env_refs(v) {
            push(r);
        }
    }
    if let Some(u) = &spec.url {
        for r in extract_env_refs(u) {
            push(r);
        }
    }
    out
}

fn build_mcp_equipment(
    id: String,
    name: String,
    domain: BusinessDomain,
    summary: String,
    source_id: String,
    source_name: String,
    tags: Vec<String>,
    market_item: Option<&MarketItem>,
    weapon: Option<&WeaponItem>,
    spec: Option<&McpServerSpec>,
    manifest: &EnvManifest,
) -> Equipment {
    let ownership = if let Some(w) = weapon {
        if w.equipped {
            EquipmentOwnership::Equipped
        } else {
            EquipmentOwnership::Stashed
        }
    } else if let Some(item) = market_item {
        map_ownership(item.ownership)
    } else {
        EquipmentOwnership::Remote
    };

    let locked = manifest.agent_api.protected_mcps.iter().any(|p| p == &id);
    let hotbar = manifest.gateway.hotbar.iter().any(|h| h == &id);

    let (pinned, warning) = if let Some(sp) = spec {
        assess_supply_chain(sp.command.as_deref(), &sp.args, sp.url.as_deref())
    } else if let Some(item) = market_item {
        (item.pinned, item.supply_chain_warning.clone())
    } else {
        (true, None)
    };

    let mut effects = Vec::new();
    if let Some(w) = weapon {
        for eff in &w.status_effects {
            push_effect(&mut effects, map_loadout_effect(*eff));
        }
    }
    if locked {
        push_effect(&mut effects, StatusEffect::Locked);
    }
    if !pinned {
        push_effect(&mut effects, StatusEffect::Unpinned);
    }

    let weight = if let Some(w) = weapon {
        EquipmentWeight {
            tokens: w.est_tokens,
            tools: w.est_tools,
        }
    } else if let Some(item) = market_item {
        EquipmentWeight {
            tokens: item.est_tokens,
            tools: item.est_tools,
        }
    } else {
        EquipmentWeight {
            tokens: 0,
            tools: 0,
        }
    };

    let transport = spec
        .map(McpServerSpec::inferred_transport)
        .or_else(|| market_item.and_then(|i| parse_transport(i.transport.as_deref())));

    let endpoint = if let Some(sp) = spec {
        sp.url
            .clone()
            .or_else(|| sp.command.clone())
            .filter(|s| !s.is_empty())
    } else if let Some(item) = market_item {
        item.url
            .clone()
            .or_else(|| item.command.clone())
            .filter(|s| !s.is_empty())
    } else {
        None
    };

    let args = spec
        .map(|s| s.args.clone())
        .or_else(|| market_item.map(|i| i.args.clone()))
        .unwrap_or_default();

    let env_vars = spec
        .map(collect_spec_env_vars)
        .or_else(|| market_item.map(|i| i.env_vars.clone()))
        .unwrap_or_default();

    let harnesses = spec
        .map(|s| s.harnesses.clone())
        .or_else(|| market_item.map(|i| i.harnesses.clone()))
        .unwrap_or_default();

    let health_status = if ownership == EquipmentOwnership::Remote {
        HealthStatusCode::Unprobed
    } else if let Some(w) = weapon {
        parse_health_status(&w.health_status)
    } else {
        HealthStatusCode::Unprobed
    };

    let issues = weapon.map(|w| w.issues.clone()).unwrap_or_default();

    Equipment {
        id,
        name,
        kind: EquipmentKind::Mcp,
        domain,
        summary,
        ownership,
        source_id,
        source_name,
        weight,
        effects,
        seal_detail: weapon.and_then(|w| w.seal_detail.clone()),
        supply_chain: SupplyChainInfo { pinned, warning },
        hotbar,
        locked,
        transport,
        endpoint,
        args,
        env_vars,
        harnesses,
        health_status,
        issues,
        tags,
        path: None,
    }
}

fn build_skill_equipment(
    id: String,
    name: String,
    domain: BusinessDomain,
    summary: String,
    source_id: String,
    source_name: String,
    tags: Vec<String>,
    market_item: Option<&MarketItem>,
    chip: Option<&SkillChip>,
    skill_entry: Option<&SkillEntry>,
    probe: bool,
) -> Equipment {
    let ownership = if let Some(c) = chip {
        if c.equipped {
            EquipmentOwnership::Equipped
        } else {
            EquipmentOwnership::Stashed
        }
    } else if let Some(item) = market_item {
        map_ownership(item.ownership)
    } else {
        EquipmentOwnership::Remote
    };

    let (pinned, warning) = market_item
        .map(|i| (i.pinned, i.supply_chain_warning.clone()))
        .unwrap_or((true, None));

    let mut effects = Vec::new();
    if let Some(c) = chip {
        for eff in &c.status_effects {
            push_effect(&mut effects, map_loadout_effect(*eff));
        }
    }
    if !pinned {
        push_effect(&mut effects, StatusEffect::Unpinned);
    }

    let tokens = chip
        .map(|c| c.est_tokens)
        .or_else(|| market_item.map(|i| i.est_tokens))
        .unwrap_or(0);

    let health_status = if !probe || ownership != EquipmentOwnership::Equipped {
        HealthStatusCode::Unprobed
    } else if effects.contains(&StatusEffect::Corrupted) {
        HealthStatusCode::Unhealthy
    } else if effects.contains(&StatusEffect::Warning) {
        HealthStatusCode::Degraded
    } else {
        HealthStatusCode::Healthy
    };

    let mut issues = Vec::new();
    if let Some(sk) = skill_entry {
        issues.extend(sk.security_flags.iter().cloned());
        issues.extend(sk.warnings.iter().cloned());
    }

    Equipment {
        id,
        name,
        kind: EquipmentKind::Skill,
        domain,
        summary,
        ownership,
        source_id,
        source_name,
        weight: EquipmentWeight { tokens, tools: 0 },
        effects,
        seal_detail: None,
        supply_chain: SupplyChainInfo { pinned, warning },
        hotbar: false,
        locked: false,
        transport: None,
        endpoint: None,
        args: Vec::new(),
        env_vars: Vec::new(),
        harnesses: market_item.map(|i| i.harnesses.clone()).unwrap_or_default(),
        health_status,
        issues,
        tags,
        path: chip.map(|c| c.path.clone()),
    }
}

fn compute_profile_match_pct(
    prof_mcps: &[String],
    prof_skills: &[String],
    equipped_mcps: &BTreeSet<String>,
    equipped_skills: &BTreeSet<String>,
) -> u8 {
    let prof_mcp_set: BTreeSet<&str> = prof_mcps.iter().map(String::as_str).collect();
    let prof_skill_set: BTreeSet<&str> = prof_skills.iter().map(String::as_str).collect();
    let matched_mcps = prof_mcps
        .iter()
        .filter(|id| equipped_mcps.contains(id.as_str()))
        .count();
    let matched_skills = prof_skills
        .iter()
        .filter(|id| equipped_skills.contains(id.as_str()))
        .count();
    let extra_mcps = equipped_mcps
        .iter()
        .filter(|id| !prof_mcp_set.contains(id.as_str()))
        .count();
    let extra_skills = equipped_skills
        .iter()
        .filter(|id| !prof_skill_set.contains(id.as_str()))
        .count();
    let denom = prof_mcps.len() + prof_skills.len() + extra_mcps + extra_skills;
    if denom == 0 {
        100
    } else {
        (((matched_mcps + matched_skills) * 100) / denom).min(100) as u8
    }
}

pub fn build_workbench_state(st: &AppState, probe: bool, refresh: bool) -> Result<WorkbenchState> {
    let manifest = sync_manifest_from_disk(st);
    let home = st.engine.home.clone();
    let data_dir = app_data_dir(st);
    let guard_status = st.guard.status();
    let guard_running = !guard_status.paused;

    let loadout = build_loadout_view(&home, &manifest, &st.engine, guard_running, probe)?;
    let market = build_market_catalog(&home, &data_dir, &manifest, refresh, None, None, None);
    let skills_report: SkillsReport = scan_skills(&home, &manifest);

    let weapons_by_id: BTreeMap<&str, &WeaponItem> = loadout
        .slots
        .weapons
        .iter()
        .map(|w| (w.name.as_str(), w))
        .collect();
    let chips_by_id: BTreeMap<&str, &SkillChip> = loadout
        .slots
        .chips
        .iter()
        .map(|c| (c.name.as_str(), c))
        .collect();
    let skills_by_id: BTreeMap<&str, &SkillEntry> = skills_report
        .skills
        .iter()
        .map(|s| (s.name.as_str(), s))
        .collect();

    let mut equipment = Vec::with_capacity(market.items.len());
    let mut seen: HashSet<(EquipmentKind, String)> = HashSet::new();

    for item in &market.items {
        let kind = match item.kind {
            MarketItemKind::Mcp => EquipmentKind::Mcp,
            MarketItemKind::Skill => EquipmentKind::Skill,
        };
        if !seen.insert((kind, item.id.clone())) {
            continue;
        }
        let eq = match kind {
            EquipmentKind::Mcp => build_mcp_equipment(
                item.id.clone(),
                item.name.clone(),
                item.domain,
                item.summary.clone(),
                item.source_id.clone(),
                item.source_name.clone(),
                item.tags.clone(),
                Some(item),
                weapons_by_id.get(item.id.as_str()).copied(),
                manifest.mcp_servers.get(&item.id),
                &manifest,
            ),
            EquipmentKind::Skill => build_skill_equipment(
                item.id.clone(),
                item.name.clone(),
                item.domain,
                item.summary.clone(),
                item.source_id.clone(),
                item.source_name.clone(),
                item.tags.clone(),
                Some(item),
                chips_by_id.get(item.id.as_str()).copied(),
                skills_by_id.get(item.id.as_str()).copied(),
                probe,
            ),
        };
        equipment.push(eq);
    }

    for w in &loadout.slots.weapons {
        if seen.insert((EquipmentKind::Mcp, w.name.clone())) {
            let spec = manifest.mcp_servers.get(&w.name);
            equipment.push(build_mcp_equipment(
                w.name.clone(),
                w.name.clone(),
                BusinessDomain::Engineering,
                w.endpoint.clone(),
                "local-warehouse".into(),
                "Local Warehouse".into(),
                vec!["local".into()],
                None,
                Some(w),
                spec,
                &manifest,
            ));
        }
    }

    for c in &loadout.slots.chips {
        if seen.insert((EquipmentKind::Skill, c.name.clone())) {
            equipment.push(build_skill_equipment(
                c.name.clone(),
                c.name.clone(),
                BusinessDomain::Engineering,
                format!("Installed skill `{}`", c.name),
                "local-warehouse".into(),
                "Local Warehouse".into(),
                vec!["local".into()],
                None,
                Some(c),
                skills_by_id.get(c.name.as_str()).copied(),
                probe,
            ));
        }
    }

    let equipped_mcps: BTreeSet<String> = equipment
        .iter()
        .filter(|e| e.kind == EquipmentKind::Mcp && e.ownership == EquipmentOwnership::Equipped)
        .map(|e| e.id.clone())
        .collect();
    let equipped_skills: BTreeSet<String> = equipment
        .iter()
        .filter(|e| e.kind == EquipmentKind::Skill && e.ownership == EquipmentOwnership::Equipped)
        .map(|e| e.id.clone())
        .collect();

    let equipped_mcps_count = equipped_mcps.len();
    let stashed_mcps_count = equipment
        .iter()
        .filter(|e| e.kind == EquipmentKind::Mcp && e.ownership == EquipmentOwnership::Stashed)
        .count();
    let equipped_skills_count = equipped_skills.len();
    let stashed_skills_count = equipment
        .iter()
        .filter(|e| e.kind == EquipmentKind::Skill && e.ownership == EquipmentOwnership::Stashed)
        .count();

    let active_set_id = manifest.active_profile.clone();
    let mut sets = Vec::with_capacity(loadout.slots.sets.len() + market.blueprints.len());
    let mut seen_sets = HashSet::new();

    for p in &loadout.slots.sets {
        let res = manifest.resolved(Some(&p.name));
        let prof_skills: Vec<String> = skills_report
            .skills
            .iter()
            .filter(|sk| res.skills.is_skill_enabled(&sk.name))
            .map(|sk| sk.name.clone())
            .collect();
        let active = p.name == active_set_id;
        let match_pct = if active {
            100
        } else {
            compute_profile_match_pct(&p.mcps, &prof_skills, &equipped_mcps, &equipped_skills)
        };
        if seen_sets.insert(p.name.clone()) {
            sets.push(LoadoutSet {
                id: p.name.clone(),
                name: p.name.clone(),
                origin: SetOrigin::Profile,
                domain: None,
                summary: p.description.clone(),
                active,
                mcps: p.mcps.clone(),
                skills: prof_skills,
                est_tokens: p.est_tokens,
                delta_tokens: p.delta_tokens,
                match_pct,
            });
        }
    }

    for bp in &market.blueprints {
        if !seen_sets.insert(bp.id.clone()) {
            continue;
        }
        let active = bp.id == active_set_id || bp.active_match_pct == 100;
        sets.push(LoadoutSet {
            id: bp.id.clone(),
            name: bp.name.clone(),
            origin: SetOrigin::Blueprint,
            domain: Some(bp.domain),
            summary: bp.summary.clone(),
            active,
            mcps: bp.mcps.clone(),
            skills: bp.skills.clone(),
            est_tokens: bp.est_tokens,
            delta_tokens: bp.delta_tokens,
            match_pct: bp.active_match_pct,
        });
    }

    let paused_until = if guard_status.paused {
        guard_status.pause_remaining_secs.map(|rem| {
            let now_secs = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            unix_secs_to_rfc3339(now_secs + rem as i64)
        })
    } else {
        None
    };

    let harnesses = loadout
        .slots
        .harnesses
        .into_iter()
        .map(|h| HarnessSlot {
            harness: h.harness,
            intact_count: h.intact_count,
            managed_count: h.managed_count,
            drifted_count: h.drifted_count,
            status: match h.status.as_str() {
                "online" => HarnessSlotStatus::Online,
                "drifted" => HarnessSlotStatus::Drifted,
                _ => HarnessSlotStatus::Idle,
            },
        })
        .collect();

    let sources = market
        .sources
        .into_iter()
        .map(|s| SourceEntry {
            id: s.id,
            name: s.name,
            kind: s.kind,
            url: s.url,
            enabled: s.enabled,
            item_count: s.item_count,
            status: parse_source_status(&s.status),
            last_error: s.last_error,
        })
        .collect();

    let revision = compute_manifest_revision(&manifest);

    // Load active ephemeral Agent session leases & pending proposals from shared SQLite
    let now_epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let lease_rows = st.engine.db.list_active_leases().unwrap_or_default();
    let leases: Vec<LeaseEntry> = lease_rows
        .iter()
        .map(|row| LeaseEntry {
            id: row.id.clone(),
            equipment_id: row.equipment_id.clone(),
            agent: row.agent.clone(),
            reason: row.reason.clone(),
            pin_hotbar: row.pin_hotbar,
            scope: row.scope.clone(),
            created_at: row.created_at.clone(),
            expires_at: row.expires_at.clone(),
            ttl_remaining_secs: (row.expires_at_epoch - now_epoch).max(0) as u64,
        })
        .collect();

    // Mark leased items in equipment list (or synthesize ephemeral entry if not persisted in env.toml)
    for row in &lease_rows {
        if let Some(existing) = equipment
            .iter_mut()
            .find(|e| e.kind == EquipmentKind::Mcp && (e.id == row.equipment_id || e.name == row.equipment_id))
        {
            existing.ownership = EquipmentOwnership::Leased;
            if row.pin_hotbar {
                existing.hotbar = true;
            }
        } else {
            let parsed_spec = serde_json::from_str::<McpServerSpec>(&row.spec_json).ok();
            let transport = parsed_spec.as_ref().map(|s| s.inferred_transport());
            let endpoint = parsed_spec
                .as_ref()
                .and_then(|s| s.url.clone().or_else(|| s.command.clone()));
            let args = parsed_spec.as_ref().map(|s| s.args.clone()).unwrap_or_default();
            let harnesses_list = parsed_spec
                .as_ref()
                .map(|s| s.harnesses.clone())
                .unwrap_or_else(|| vec!["claude".into(), "codex".into(), "antigravity".into(), "omp".into()]);
            equipment.push(Equipment {
                id: row.equipment_id.clone(),
                name: row.equipment_id.clone(),
                kind: EquipmentKind::Mcp,
                domain: BusinessDomain::Ops,
                summary: format!("Agent 临时租约 · {}", row.reason),
                ownership: EquipmentOwnership::Leased,
                source_id: "session_lease".into(),
                source_name: format!("Agent Lease ({})", row.agent),
                weight: EquipmentWeight {
                    tokens: 380,
                    tools: 8,
                },
                effects: Vec::new(),
                seal_detail: None,
                supply_chain: SupplyChainInfo {
                    pinned: true,
                    warning: None,
                },
                hotbar: row.pin_hotbar,
                locked: false,
                transport,
                endpoint,
                args,
                env_vars: Vec::new(),
                harnesses: harnesses_list,
                health_status: HealthStatusCode::Healthy,
                issues: Vec::new(),
                tags: vec!["lease".into()],
                path: None,
            });
        }
    }

    let proposals: Vec<ProposalEntry> = st
        .engine
        .db
        .list_pending_proposals()
        .unwrap_or_default()
        .into_iter()
        .map(|p| ProposalEntry {
            id: p.id,
            agent: p.agent,
            action: p.action,
            target_id: p.target_id,
            summary: p.summary,
            delta_tokens: p.delta_tokens,
            status: match p.status.as_str() {
                "approved" => ProposalStatus::Approved,
                "rejected" => ProposalStatus::Rejected,
                _ => ProposalStatus::Pending,
            },
            created_at: p.created_at,
        })
        .collect();

    Ok(WorkbenchState {
        version: 1,
        revision,
        active_set_id,
        gateway: GatewayConfig {
            enabled: loadout.gateway.enabled,
            hotbar: loadout.gateway.hotbar,
            default_lease_ttl_secs: loadout.gateway.default_lease_ttl_secs,
            binary_path: loadout.gateway.binary_path,
            prefix_stable_mode: loadout.gateway.prefix_stable_mode,
        },
        agent_api: AgentApiPolicy {
            enabled: loadout.agent_api.enabled,
            mode: loadout.agent_api.mode,
            protected_mcps: loadout.agent_api.protected_mcps,
        },
        guard: GuardSummary {
            running: guard_running,
            paused: guard_status.paused,
            paused_until,
            mode: manifest.drift.mode,
            open_breakers: guard_status.tripped_breakers,
            total_heals: guard_status.total_heals,
        },
        weight: WeightSummary {
            used_tokens: loadout.weight.used_tokens,
            max_tokens: loadout.weight.max_tokens,
            pct: loadout.weight.pct,
            tier: loadout.weight.tier,
            equipped_mcps: equipped_mcps_count,
            stashed_mcps: stashed_mcps_count,
            equipped_skills: equipped_skills_count,
            stashed_skills: stashed_skills_count,
            estimated_tools: loadout.weight.estimated_tools,
            max_tools_warn: loadout.weight.max_tools_warn,
        },
        chassis: loadout.slots.chassis,
        harnesses,
        equipment,
        sets,
        sources,
        leases,
        proposals,
        recent_events: loadout.recent_activity,
        latest_snapshot_id: loadout.latest_snapshot_id,
    })
}

pub fn build_diagnostics_state(st: &AppState) -> Result<DiagnosticsState> {
    let manifest = sync_manifest_from_disk(st);
    let data_dir = app_data_dir(st);

    let snapshots = st.engine.db.list_snapshots(50)?;
    let generations = snapshots
        .into_iter()
        .map(|s| {
            let has_manifest_toml = st
                .engine
                .db
                .get_snapshot_manifest(&s.id)
                .ok()
                .flatten()
                .is_some();
            GenerationSummary {
                id: s.id,
                created_at: s.created_at,
                reason: s.reason,
                manifest_hash: s.manifest_hash,
                has_manifest_toml,
            }
        })
        .collect();

    let raw_doctor = run_doctor(&st.engine.home, &data_dir);
    let doctor = DoctorReport {
        healthy: raw_doctor.healthy,
        checks: raw_doctor
            .checks
            .into_iter()
            .map(|c| DoctorCheck {
                name: c.name,
                status: match c.status {
                    CheckStatus::Ok => "ok",
                    CheckStatus::Warn => "warn",
                    CheckStatus::Fail => "fail",
                }
                .to_string(),
                detail: c.detail,
                fix_hint: None,
            })
            .collect(),
    };

    let raw_audit = run_audit(&st.engine.home, &manifest);
    let total_startup_tokens = raw_audit
        .budget
        .per_harness
        .iter()
        .map(|h| h.estimated_tokens)
        .max()
        .unwrap_or(0);
    let audit = AuditReport {
        findings: raw_audit
            .findings
            .into_iter()
            .map(|f| {
                let title = if f.harness.is_empty() {
                    f.category.clone()
                } else {
                    format!("{}: {}", f.harness, f.category)
                };
                AuditFinding {
                    severity: match f.severity {
                        Severity::Info => "info",
                        Severity::Warn => "warn",
                        Severity::Error => "error",
                    }
                    .to_string(),
                    category: f.category,
                    title,
                    detail: f.message,
                    path: f.path.map(|p| p.to_string_lossy().to_string()),
                }
            })
            .collect(),
        total_startup_tokens: Some(total_startup_tokens),
    };

    let manifest_toml = fs::read_to_string(&st.manifest_path)
        .ok()
        .unwrap_or_else(|| toml::to_string_pretty(&manifest).unwrap_or_default());

    let now_epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let since_epoch = now_epoch.saturating_sub(30 * 86_400);
    let traces = st.engine.db.query_tool_traces(since_epoch).unwrap_or_default();
    let skill_traces = st.engine.db.query_skill_traces(since_epoch).unwrap_or_default();
    let active_skills: Vec<String> = scan_skills(&st.engine.home, &manifest)
        .skills
        .into_iter()
        .filter(|s| s.enabled)
        .map(|s| s.name)
        .collect();
    let working_set = plinth_core::analyze_full_working_set(
        &manifest,
        &traces,
        &skill_traces,
        &active_skills,
        30,
        3,
    );

    Ok(DiagnosticsState {
        generations,
        doctor,
        audit,
        manifest_toml,
        kv_cache_prefix_stable: manifest.gateway.prefix_stable_mode,
        working_set,
    })
}

pub fn compute_manifest_revision(manifest: &EnvManifest) -> String {
    let serialized = toml::to_string(manifest).unwrap_or_default();
    let sha = plinth_core::CasStore::sha256_bytes(serialized.as_bytes());
    format!("rev-{}", &sha[..12.min(sha.len())])
}

fn infer_error_code(status: StatusCode, msg: &str) -> ApiErrorCode {
    let lower = msg.to_ascii_lowercase();
    if status == StatusCode::CONFLICT {
        ApiErrorCode::RevisionConflict
    } else if lower.contains("unpinned") || lower.contains("supply-chain") {
        ApiErrorCode::UnpinnedConfirmRequired
    } else if lower.contains("protected") || lower.contains("locked") {
        ApiErrorCode::LockedEquipment
    } else if lower.contains("validation failed") || lower.contains("toml syntax") {
        ApiErrorCode::ValidationFailed
    } else if status == StatusCode::NOT_FOUND {
        ApiErrorCode::NotFound
    } else if status == StatusCode::FORBIDDEN {
        ApiErrorCode::Forbidden
    } else if status == StatusCode::BAD_REQUEST {
        ApiErrorCode::BadRequest
    } else {
        ApiErrorCode::InternalError
    }
}

fn v1_error_coded(
    status: StatusCode,
    code: ApiErrorCode,
    msg: impl Into<String>,
    retryable: bool,
    current_revision: Option<String>,
) -> Response {
    let text = msg.into();
    (
        status,
        Json(serde_json::json!({
            "ok": false,
            "code": code,
            "error": text,
            "message": text,
            "retryable": retryable,
            "current_revision": current_revision,
        })),
    )
        .into_response()
}

fn v1_error(status: StatusCode, msg: impl Into<String>) -> Response {
    let text = msg.into();
    let code = infer_error_code(status, &text);
    let retryable = matches!(
        code,
        ApiErrorCode::RevisionConflict | ApiErrorCode::InternalError
    );
    v1_error_coded(status, code, text, retryable, None)
}

fn check_expected_revision(
    expected: Option<&str>,
    manifest: &EnvManifest,
) -> Result<(), Response> {
    let Some(exp) = expected.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    let current = compute_manifest_revision(manifest);
    if exp != current {
        return Err(v1_error_coded(
            StatusCode::CONFLICT,
            ApiErrorCode::RevisionConflict,
            format!(
                "Revision conflict: expected `{}` but current manifest revision is `{}` (updated externally by CLI or Agent)",
                exp, current
            ),
            true,
            Some(current),
        ));
    }
    Ok(())
}

fn map_v1_market_error(err: anyhow::Error) -> Response {
    let msg = err.to_string();
    let code = if msg.contains("unknown market item") || msg.contains("unknown blueprint") {
        StatusCode::NOT_FOUND
    } else if msg.contains("invalid install mode")
        || msg.contains("validation failed")
        || msg.contains("unpinned")
        || msg.contains("supply-chain policy")
        || msg.contains("unsafe skill name")
        || msg.contains("path traversal")
    {
        StatusCode::BAD_REQUEST
    } else {
        StatusCode::INTERNAL_SERVER_ERROR
    };
    v1_error(code, msg)
}

fn build_command_response(
    st: &AppState,
    command: &str,
    message: String,
    snapshot_id: Option<String>,
    refresh: bool,
) -> Result<CommandResponse, Response> {
    let workbench = build_workbench_state(st, false, refresh)
        .map_err(|e| v1_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(CommandResponse {
        ok: true,
        command: command.to_string(),
        message,
        snapshot_id,
        workbench,
    })
}

fn write_toml_atomic(path: &Path, content: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let seq = ATOMIC_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_file_name(format!(".env-toml-{}-{}.tmp", std::process::id(), seq));
    fs::write(&tmp, content.as_bytes())?;
    fs::rename(&tmp, path)?;
    Ok(())
}

fn validate_blocking_manifest(manifest: &EnvManifest) -> Result<(), Response> {
    let val = manifest.validate();
    if !val.valid {
        let errs: Vec<String> = val
            .issues
            .iter()
            .filter(|i| i.is_error)
            .map(|i| format!("{}: {}", i.path, i.message))
            .collect();
        return Err(v1_error(
            StatusCode::BAD_REQUEST,
            format!("manifest validation failed: {}", errs.join("; ")),
        ));
    }
    Ok(())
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

fn apply_saved_manifest(
    st: &AppState,
    prev_toml: Option<&str>,
    candidate: &EnvManifest,
    apply_reason: &str,
) -> Result<Option<String>, Response> {
    let apply_rep = st
        .engine
        .apply_with_prev_manifest(candidate, apply_reason, prev_toml)
        .map_err(|e| {
            let msg = e.to_string();
            let code = if msg.contains("manifest validation failed") {
                StatusCode::BAD_REQUEST
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            };
            v1_error(code, msg)
        })?;
    let _ = st.guard.reload(&st.engine.home, candidate);
    Ok(apply_rep.snapshot_id)
}

fn commit_manifest_change(
    st: &AppState,
    m: &mut EnvManifest,
    candidate: EnvManifest,
    prev_toml: Option<&str>,
    apply_reason: &str,
    audit_event: &str,
    audit_target: &str,
    audit_detail: &str,
) -> Result<Option<String>, Response> {
    validate_blocking_manifest(&candidate)?;
    candidate
        .save(&st.manifest_path)
        .map_err(|e| v1_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    *m = candidate.clone();
    let snap = apply_saved_manifest(st, prev_toml, &candidate, apply_reason)?;
    let _ = st
        .engine
        .db
        .log_audit(audit_event, "web_v1", audit_target, audit_detail, 0.0, true);
    Ok(snap)
}

async fn run_blocking_v1<F>(f: F) -> Response
where
    F: FnOnce() -> Result<CommandResponse, Response> + Send + 'static,
{
    match tokio::task::spawn_blocking(f).await {
        Ok(Ok(resp)) => Json(resp).into_response(),
        Ok(Err(resp)) => resp,
        Err(e) => v1_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocSection {
    pub level: u8,
    pub title: String,
    pub bytes: usize,
    pub est_tokens: usize,
    pub body: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompanionFileEntry {
    pub rel_path: String,
    pub bytes: usize,
    pub est_tokens: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EquipmentDocResponse {
    pub id: String,
    pub kind: String,
    pub doc_type: String,
    pub source_path: Option<String>,
    pub frontmatter_raw: Option<String>,
    pub frontmatter_bytes: usize,
    pub frontmatter_tokens: usize,
    pub body_bytes: usize,
    pub body_tokens: usize,
    pub raw_markdown: String,
    pub sections: Vec<DocSection>,
    pub companion_files: Vec<CompanionFileEntry>,
    pub active_file: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct EquipmentDocQuery {
    #[serde(default)]
    pub file: Option<String>,
}

fn split_frontmatter_and_body(raw: &str) -> (Option<String>, String) {
    let mut lines = raw.lines();
    if lines.next().map(|l| l.trim()) != Some("---") {
        return (None, raw.to_string());
    }
    let mut fm = Vec::new();
    let mut rest = Vec::new();
    let mut in_fm = true;
    for line in lines {
        if in_fm && line.trim() == "---" {
            in_fm = false;
            continue;
        }
        if in_fm {
            fm.push(line);
        } else {
            rest.push(line);
        }
    }
    if in_fm {
        (None, raw.to_string())
    } else {
        (Some(fm.join("\n")), rest.join("\n"))
    }
}

fn parse_markdown_sections(body: &str) -> Vec<DocSection> {
    let mut sections: Vec<DocSection> = Vec::new();
    let mut cur_title = "概览 / 前言".to_string();
    let mut cur_level: u8 = 1;
    let mut cur_lines: Vec<&str> = Vec::new();
    let mut in_fence = false;

    let flush = |sections: &mut Vec<DocSection>, level: u8, title: &str, lines: &[&str]| {
        let text = lines.join("\n").trim().to_string();
        if text.is_empty() && title == "概览 / 前言" {
            return;
        }
        let bytes = text.len();
        sections.push(DocSection {
            level,
            title: title.to_string(),
            bytes,
            est_tokens: (bytes + 3) / 4,
            body: text,
        });
    };

    for line in body.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
        }
        if !in_fence && trimmed.starts_with('#') {
            let hashes = trimmed.chars().take_while(|&c| c == '#').count();
            if (1..=3).contains(&hashes) {
                let heading = trimmed[hashes..].trim();
                if !heading.is_empty() {
                    flush(&mut sections, cur_level, &cur_title, &cur_lines);
                    cur_level = hashes as u8;
                    cur_title = heading.to_string();
                    cur_lines.clear();
                    continue;
                }
            }
        }
        cur_lines.push(line);
    }
    flush(&mut sections, cur_level, &cur_title, &cur_lines);
    sections
}

fn collect_companion_files(dir: &std::path::Path) -> Vec<CompanionFileEntry> {
    let mut out = Vec::new();
    let mut stack = vec![(dir.to_path_buf(), String::new())];
    while let Some((cur, prefix)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&cur) else { continue };
        for entry in rd.flatten() {
            let p = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || name == "node_modules" {
                continue;
            }
            let rel = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{}/{}", prefix, name)
            };
            if p.is_dir() && prefix.matches('/').count() < 2 {
                stack.push((p, rel));
            } else if p.is_file() {
                let bytes = std::fs::metadata(&p).map(|m| m.len() as usize).unwrap_or(0);
                out.push(CompanionFileEntry {
                    rel_path: rel,
                    bytes,
                    est_tokens: (bytes + 3) / 4,
                });
            }
            if out.len() >= 24 {
                break;
            }
        }
    }
    out.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    out
}

fn build_equipment_doc(
    st: &AppState,
    id: &str,
    rel_file: Option<&str>,
) -> Result<EquipmentDocResponse, Response> {
    if let Some(rf) = rel_file {
        if rf.contains("..") || rf.starts_with('/') || rf.starts_with('\\') {
            return Err(v1_error(StatusCode::BAD_REQUEST, "Invalid companion file path"));
        }
    }
    let m = sync_manifest_from_disk(st);
    let home = &st.engine.home;
    let store_dir = plinth_core::expand_home(&m.skills.store_dir, home);
    let vault_dir = store_dir
        .parent()
        .map(|p| p.join("skills-vault"))
        .unwrap_or_else(|| home.join(".agents/skills-vault"));

    // 1. Check skill directory (active store_dir first, then sibling skills-vault)
    let skill_dir = [store_dir.join(id), vault_dir.join(id)]
        .into_iter()
        .find(|d| d.join("SKILL.md").is_file());

    if let Some(dir) = skill_dir {
        let target_rel = rel_file.unwrap_or("SKILL.md");
        let file_path = dir.join(target_rel);
        if !file_path.is_file() {
            return Err(v1_error(
                StatusCode::NOT_FOUND,
                format!("File `{}` not found in skill `{}`", target_rel, id),
            ));
        }
        let raw = std::fs::read_to_string(&file_path)
            .map_err(|e| v1_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        let (fm_raw, body) = split_frontmatter_and_body(&raw);
        let fm_bytes = fm_raw.as_ref().map(|s| s.len()).unwrap_or(0);
        let body_bytes = body.len();
        let sections = parse_markdown_sections(&body);
        let companion_files = collect_companion_files(&dir);
        return Ok(EquipmentDocResponse {
            id: id.to_string(),
            kind: "skill".to_string(),
            doc_type: target_rel.to_string(),
            source_path: Some(file_path.to_string_lossy().to_string()),
            frontmatter_raw: fm_raw,
            frontmatter_bytes: fm_bytes,
            frontmatter_tokens: (fm_bytes + 3) / 4,
            body_bytes,
            body_tokens: (body_bytes + 3) / 4,
            raw_markdown: raw,
            sections,
            companion_files,
            active_file: Some(target_rel.to_string()),
        });
    }

    // 2. Check MCP server in manifest (or builtin catalog)
    let spec_opt = m.mcp_servers.get(id).cloned();
    let mut candidate_readmes: Vec<std::path::PathBuf> = Vec::new();
    if let Some(spec) = &spec_opt {
        if let Some(cwd) = &spec.cwd {
            let p = plinth_core::expand_home(cwd, home);
            candidate_readmes.push(p.join("README.md"));
        }
        if let Some(cmd) = &spec.command {
            let p = plinth_core::expand_home(cmd, home);
            if let Some(parent) = p.parent() {
                candidate_readmes.push(parent.join("README.md"));
                if let Some(gp) = parent.parent() {
                    candidate_readmes.push(gp.join("README.md"));
                }
            }
        }
    }
    if id == "plinth" {
        if let Ok(cwd) = std::env::current_dir() {
            candidate_readmes.push(cwd.join("README.md"));
        }
    }

    if let Some(readme_path) = candidate_readmes.into_iter().find(|p| p.is_file()) {
        let raw = std::fs::read_to_string(&readme_path)
            .map_err(|e| v1_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        let sections = parse_markdown_sections(&raw);
        let body_bytes = raw.len();
        return Ok(EquipmentDocResponse {
            id: id.to_string(),
            kind: "mcp".to_string(),
            doc_type: "README.md".to_string(),
            source_path: Some(readme_path.to_string_lossy().to_string()),
            frontmatter_raw: None,
            frontmatter_bytes: 0,
            frontmatter_tokens: 0,
            body_bytes,
            body_tokens: (body_bytes + 3) / 4,
            raw_markdown: raw,
            sections,
            companion_files: Vec::new(),
            active_file: Some("README.md".to_string()),
        });
    }

    // Fallback: synthesize structured Markdown README from live MCP spec
    let raw = if let Some(spec) = spec_opt {
        let transport = format!("{:?}", spec.inferred_transport()).to_lowercase();
        let endpoint = spec
            .url
            .clone()
            .or(spec.command.clone())
            .unwrap_or_else(|| "builtin".to_string());
        let env_list = if spec.env_vars.is_empty() && spec.env.is_empty() {
            "无显式环境变量依赖".to_string()
        } else {
            let mut vars: Vec<String> = spec.env_vars.clone();
            vars.extend(spec.env.keys().cloned());
            vars.into_iter()
                .map(|v| format!("- `${{env:{}}}`", v))
                .collect::<Vec<_>>()
                .join("\n")
        };
        format!(
            "# {id}\n\n## 接入概览\n\n- **类型**: MCP Server (`{transport}`)\n- **端点 / 命令**: `{endpoint}`\n- **投影宿主**: `{}`\n- **状态**: `{}`\n\n## 启动参数\n\n```json\n{}\n```\n\n## 环境变量与密钥引用\n\n{}\n",
            spec.harnesses.join(", "),
            if spec.enabled { "equipped" } else { "stashed" },
            serde_json::to_string_pretty(&spec.args).unwrap_or_else(|_| "[]".into()),
            env_list,
        )
    } else {
        format!(
            "# {id}\n\n## 能力说明\n\n该能力来自内置目录或外部市场源，尚未在本机 `env.toml` 或 `~/.agents/skills-vault/` 中检出本地 `README.md` / `SKILL.md`。\n\n## 下一步\n\n- 启用/安装后即可在右侧栏直接渐进式展开本地文档与章节大纲。\n"
        )
    };
    let sections = parse_markdown_sections(&raw);
    let body_bytes = raw.len();
    Ok(EquipmentDocResponse {
        id: id.to_string(),
        kind: "mcp".to_string(),
        doc_type: "README.md (generated)".to_string(),
        source_path: None,
        frontmatter_raw: None,
        frontmatter_bytes: 0,
        frontmatter_tokens: 0,
        body_bytes,
        body_tokens: (body_bytes + 3) / 4,
        raw_markdown: raw,
        sections,
        companion_files: Vec::new(),
        active_file: None,
    })
}

pub async fn api_v1_equipment_doc(
    State(st): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<EquipmentDocQuery>,
) -> Response {
    match tokio::task::spawn_blocking(move || build_equipment_doc(&st, &id, q.file.as_deref())).await
    {
        Ok(Ok(doc)) => Json(doc).into_response(),
        Ok(Err(resp)) => resp,
        Err(e) => v1_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn api_v1_workbench(
    State(st): State<Arc<AppState>>,
    Query(q): Query<WorkbenchQuery>,
) -> Response {
    match tokio::task::spawn_blocking(move || build_workbench_state(&st, q.probe, q.refresh)).await {
        Ok(Ok(wb)) => Json(wb).into_response(),
        Ok(Err(e)) => v1_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
        Err(e) => v1_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn api_v1_diagnostics(State(st): State<Arc<AppState>>) -> Response {
    match tokio::task::spawn_blocking(move || build_diagnostics_state(&st)).await {
        Ok(Ok(diag)) => Json(diag).into_response(),
        Ok(Err(e)) => v1_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
        Err(e) => v1_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn api_v1_generation_diff(
    State(st): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    match tokio::task::spawn_blocking(move || st.engine.snapshot_diff(&id)).await {
        Ok(Ok(entries)) => {
            let mapped: Vec<GenerationDiffEntry> = entries
                .into_iter()
                .map(|e| GenerationDiffEntry {
                    target_path: e.target_path,
                    status: e.status,
                    snapshot_sha: e.snapshot_sha,
                    current_sha: e.current_sha,
                })
                .collect();
            Json(mapped).into_response()
        }
        Ok(Err(e)) => v1_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
        Err(e) => v1_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn api_v1_equipment_command(
    headers: HeaderMap,
    State(st): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<EquipmentCommandReq>,
) -> Response {
    if let Err(resp) = check_write_auth(&headers) {
        return resp;
    }
    let id = id.trim().to_string();
    if id.is_empty() {
        return v1_error(StatusCode::BAD_REQUEST, "equipment `id` cannot be empty");
    }

    run_blocking_v1(move || {
        let home = st.engine.home.clone();
        let data_dir = app_data_dir(&st);
        let allow_unpinned = req.allow_unpinned.unwrap_or(false);
        let harnesses_override = req.harnesses;
        let expected_rev = req.expected_revision.clone();

        {
            let mut m = st.manifest.lock().unwrap();
            sync_manifest_locked(&st, &mut m);
            check_expected_revision(expected_rev.as_deref(), &m)?;
        }

        match req.action {
            EquipmentAction::Equip => {
                let (command_msg, snapshot_id) = {
                    let mut m = st.manifest.lock().unwrap();
                    sync_manifest_locked(&st, &mut m);

                    if m.mcp_servers.contains_key(&id) {
                        let prev = fs::read_to_string(&st.manifest_path).ok();
                        let mut candidate = m.clone();
                        if let Some(spec) = candidate.mcp_servers.get_mut(&id) {
                            spec.enabled = true;
                            if let Some(hs) = harnesses_override.as_ref().filter(|h| !h.is_empty()) {
                                spec.harnesses = hs.clone();
                            }
                        }
                        ensure_mcp_in_active_profile(&mut candidate, &id);
                        let msg = format!("Equipped MCP `{}`", id);
                        let snap = commit_manifest_change(
                            &st,
                            &mut m,
                            candidate,
                            prev.as_deref(),
                            &format!("v1_equipment_equip:{}", id),
                            "equipment_equip",
                            &format!("mcp_servers.{}", id),
                            &msg,
                        )?;
                        (msg, snap)
                    } else if scan_skills(&home, &m).skills.iter().any(|s| s.name == id) {
                        let prev = fs::read_to_string(&st.manifest_path).ok();
                        let mut candidate = m.clone();
                        set_skill_enabled_in_manifest(&mut candidate, &id, true);
                        let msg = format!("Equipped skill `{}`", id);
                        let snap = commit_manifest_change(
                            &st,
                            &mut m,
                            candidate,
                            prev.as_deref(),
                            &format!("v1_equipment_equip:{}", id),
                            "equipment_equip",
                            &format!("skills.{}", id),
                            &msg,
                        )?;
                        (msg, snap)
                    } else {
                        let mut candidate = m.clone();
                        let rep = install_market_item(
                            &home,
                            &data_dir,
                            &mut candidate,
                            &st.manifest_path,
                            &st.engine,
                            &id,
                            "equip",
                            harnesses_override,
                            "web_v1",
                            allow_unpinned,
                        )
                        .map_err(map_v1_market_error)?;
                        *m = candidate.clone();
                        let _ = st.guard.reload(&home, &candidate);
                        (format!("Equipped `{}` from catalog", id), rep.snapshot_id)
                    }
                };
                build_command_response(&st, "equipment.equip", command_msg, snapshot_id, false)
            }
            EquipmentAction::Stash => {
                let (command_msg, snapshot_id) = {
                    let mut m = st.manifest.lock().unwrap();
                    sync_manifest_locked(&st, &mut m);

                    let is_local_skill =
                        !m.mcp_servers.contains_key(&id) && scan_skills(&home, &m).skills.iter().any(|s| s.name == id);
                    if !is_local_skill && m.agent_api.protected_mcps.iter().any(|p| p == &id) {
                        return Err(v1_error(
                            StatusCode::BAD_REQUEST,
                            format!("MCP `{}` is protected by agent_api.protected_mcps and cannot be stashed", id),
                        ));
                    }

                    if m.mcp_servers.contains_key(&id) {
                        let prev = fs::read_to_string(&st.manifest_path).ok();
                        let mut candidate = m.clone();
                        if let Some(spec) = candidate.mcp_servers.get_mut(&id) {
                            spec.enabled = false;
                        }
                        let msg = format!("Stashed MCP `{}`", id);
                        let snap = commit_manifest_change(
                            &st,
                            &mut m,
                            candidate,
                            prev.as_deref(),
                            &format!("v1_equipment_stash:{}", id),
                            "equipment_stash",
                            &format!("mcp_servers.{}", id),
                            &msg,
                        )?;
                        (msg, snap)
                    } else if is_local_skill {
                        let prev = fs::read_to_string(&st.manifest_path).ok();
                        let mut candidate = m.clone();
                        set_skill_enabled_in_manifest(&mut candidate, &id, false);
                        let msg = format!("Stashed skill `{}`", id);
                        let snap = commit_manifest_change(
                            &st,
                            &mut m,
                            candidate,
                            prev.as_deref(),
                            &format!("v1_equipment_stash:{}", id),
                            "equipment_stash",
                            &format!("skills.{}", id),
                            &msg,
                        )?;
                        (msg, snap)
                    } else {
                        let mut candidate = m.clone();
                        let rep = install_market_item(
                            &home,
                            &data_dir,
                            &mut candidate,
                            &st.manifest_path,
                            &st.engine,
                            &id,
                            "stash",
                            harnesses_override,
                            "web_v1",
                            allow_unpinned,
                        )
                        .map_err(map_v1_market_error)?;
                        *m = candidate.clone();
                        let _ = st.guard.reload(&home, &candidate);
                        (format!("Stashed `{}` into warehouse", id), rep.snapshot_id)
                    }
                };
                build_command_response(&st, "equipment.stash", command_msg, snapshot_id, false)
            }
            EquipmentAction::Unseal => {
                let (changed, snapshot_id) = {
                    let mut m = st.manifest.lock().unwrap();
                    sync_manifest_locked(&st, &mut m);
                    let prev = fs::read_to_string(&st.manifest_path).ok();
                    let mut candidate = m.clone();
                    let Some(spec) = candidate.mcp_servers.get_mut(&id) else {
                        return Err(v1_error(
                            StatusCode::NOT_FOUND,
                            format!("unknown MCP server `{}`", id),
                        ));
                    };
                    let changed = unseal_mcp_spec(spec);
                    let snap = if changed {
                        commit_manifest_change(
                            &st,
                            &mut m,
                            candidate,
                            prev.as_deref(),
                            &format!("v1_equipment_unseal:{}", id),
                            "armory_unseal",
                            &format!("mcp_servers.{}", id),
                            &format!("Unsealed MCP server `{}`", id),
                        )?
                    } else {
                        None
                    };
                    (changed, snap)
                };
                let msg = if changed {
                    format!("Unsealed MCP `{}`", id)
                } else {
                    format!("MCP `{}` was already unsealed", id)
                };
                build_command_response(&st, "equipment.unseal", msg, snapshot_id, false)
            }
            EquipmentAction::ToggleHotbar => {
                let (pinned, snapshot_id) = {
                    let mut m = st.manifest.lock().unwrap();
                    sync_manifest_locked(&st, &mut m);
                    let prev = fs::read_to_string(&st.manifest_path).ok();
                    let mut candidate = m.clone();
                    let pinned = if let Some(pos) =
                        candidate.gateway.hotbar.iter().position(|h| h == &id)
                    {
                        candidate.gateway.hotbar.remove(pos);
                        false
                    } else if candidate.mcp_servers.contains_key(&id) {
                        candidate.gateway.hotbar.push(id.clone());
                        true
                    } else {
                        return Err(v1_error(
                            StatusCode::NOT_FOUND,
                            format!("unknown MCP server `{}`", id),
                        ));
                    };
                    let snap = commit_manifest_change(
                        &st,
                        &mut m,
                        candidate,
                        prev.as_deref(),
                        &format!("v1_equipment_hotbar:{}", id),
                        "gateway_hotbar",
                        &format!("gateway.hotbar.{}", id),
                        &format!("hotbar `{}`={}", id, pinned),
                    )?;
                    (pinned, snap)
                };
                let msg = if pinned {
                    format!("Pinned `{}` to gateway hotbar", id)
                } else {
                    format!("Unpinned `{}` from gateway hotbar", id)
                };
                build_command_response(&st, "equipment.toggle_hotbar", msg, snapshot_id, false)
            }
        }
    })
    .await
}

pub async fn api_v1_set_apply(
    headers: HeaderMap,
    State(st): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    body: Bytes,
) -> Response {
    if let Err(resp) = check_write_auth(&headers) {
        return resp;
    }
    let id = id.trim().to_string();
    if id.is_empty() {
        return v1_error(StatusCode::BAD_REQUEST, "set `id` cannot be empty");
    }
    let req: SetApplyReq = if body.iter().all(|b| b.is_ascii_whitespace()) {
        SetApplyReq::default()
    } else {
        serde_json::from_slice(&body).unwrap_or_default()
    };

    run_blocking_v1(move || {
        let home = st.engine.home.clone();
        let data_dir = app_data_dir(&st);
        let (msg, snapshot_id) = {
            let mut m = st.manifest.lock().unwrap();
            sync_manifest_locked(&st, &mut m);
            check_expected_revision(req.expected_revision.as_deref(), &m)?;
            if m.profiles.contains_key(&id) {
                let prev = fs::read_to_string(&st.manifest_path).ok();
                let mut candidate = m.clone();
                candidate.active_profile = id.clone();
                let msg = format!("Switched to profile `{}`", id);
                let snap = commit_manifest_change(
                    &st,
                    &mut m,
                    candidate,
                    prev.as_deref(),
                    &format!("v1_set_apply:{}", id),
                    "profile_switch",
                    &format!("profiles.{}", id),
                    &msg,
                )?;
                (msg, snap)
            } else {
                let mut candidate = m.clone();
                let rep = apply_business_blueprint(
                    &home,
                    &data_dir,
                    &mut candidate,
                    &st.manifest_path,
                    &st.engine,
                    &id,
                    "web_v1",
                )
                .map_err(map_v1_market_error)?;
                *m = candidate.clone();
                let _ = st.guard.reload(&home, &candidate);
                (format!("Applied blueprint `{}`", rep.name), rep.snapshot_id)
            }
        };
        build_command_response(&st, "sets.apply", msg, snapshot_id, false)
    })
    .await
}

pub async fn api_v1_gateway(
    headers: HeaderMap,
    State(st): State<Arc<AppState>>,
    Json(req): Json<GatewayCommandReq>,
) -> Response {
    if let Err(resp) = check_write_auth(&headers) {
        return resp;
    }
    if req.default_lease_ttl_secs == Some(0) {
        return v1_error(
            StatusCode::BAD_REQUEST,
            "`default_lease_ttl_secs` must be >= 1",
        );
    }

    run_blocking_v1(move || {
        let (msg, snapshot_id) = {
            let mut m = st.manifest.lock().unwrap();
            sync_manifest_locked(&st, &mut m);
            check_expected_revision(req.expected_revision.as_deref(), &m)?;
            let prev = fs::read_to_string(&st.manifest_path).ok();
            let mut candidate = m.clone();
            if let Some(enabled) = req.enabled {
                candidate.gateway.enabled = enabled;
            }
            if let Some(hotbar) = req.hotbar {
                candidate.gateway.hotbar = hotbar;
            }
            if let Some(ttl) = req.default_lease_ttl_secs {
                candidate.gateway.default_lease_ttl_secs = ttl;
            }
            let msg = format!(
                "gateway enabled={} hotbar={:?} ttl={}s",
                candidate.gateway.enabled,
                candidate.gateway.hotbar,
                candidate.gateway.default_lease_ttl_secs
            );
            let snap = commit_manifest_change(
                &st,
                &mut m,
                candidate,
                prev.as_deref(),
                "v1_gateway_config",
                "gateway_config",
                "gateway",
                &msg,
            )?;
            (msg, snap)
        };
        build_command_response(&st, "gateway.update", msg, snapshot_id, false)
    })
    .await
}

pub async fn api_v1_source_upsert(
    headers: HeaderMap,
    State(st): State<Arc<AppState>>,
    Json(req): Json<SourceUpsertReq>,
) -> Response {
    if let Err(resp) = check_write_auth(&headers) {
        return resp;
    }
    if req.kind == MarketSourceKind::Builtin {
        return v1_error(
            StatusCode::BAD_REQUEST,
            "builtin source cannot be upserted via /api/v1/sources",
        );
    }
    let spec = MarketSourceSpec {
        id: req.id.trim().to_string(),
        name: req.name.trim().to_string(),
        kind: req.kind,
        url: req.url.trim().to_string(),
        enabled: req.enabled.unwrap_or(true),
        description: req.description,
    };
    if let Err(e) = validate_market_source_spec(&spec) {
        return v1_error(StatusCode::BAD_REQUEST, e.to_string());
    }

    run_blocking_v1(move || {
        let msg = {
            let mut m = st.manifest.lock().unwrap();
            sync_manifest_locked(&st, &mut m);
            let mut candidate = m.clone();
            if let Some(existing) = candidate
                .market_sources
                .iter_mut()
                .find(|s| s.id == spec.id)
            {
                *existing = spec.clone();
            } else {
                candidate.market_sources.push(spec.clone());
            }
            candidate
                .save(&st.manifest_path)
                .map_err(|e| v1_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            *m = candidate.clone();
            let _ = st.guard.reload(&st.engine.home, &candidate);
            let msg = format!("Upserted market source `{}` ({:?})", spec.name, spec.kind);
            let _ = st.engine.db.log_audit(
                "market_source",
                "web_v1",
                &format!("market_sources.{}", spec.id),
                &msg,
                0.0,
                true,
            );
            msg
        };
        build_command_response(&st, "sources.upsert", msg, None, true)
    })
    .await
}

pub async fn api_v1_source_delete(
    headers: HeaderMap,
    State(st): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if let Err(resp) = check_write_auth(&headers) {
        return resp;
    }
    let id = id.trim().to_string();
    if id.is_empty() {
        return v1_error(StatusCode::BAD_REQUEST, "source `id` cannot be empty");
    }

    run_blocking_v1(move || {
        let msg = {
            let mut m = st.manifest.lock().unwrap();
            sync_manifest_locked(&st, &mut m);
            let Some(pos) = m.market_sources.iter().position(|s| s.id == id) else {
                return Err(v1_error(
                    StatusCode::NOT_FOUND,
                    format!("unknown market source `{}`", id),
                ));
            };
            let mut candidate = m.clone();
            candidate.market_sources.remove(pos);
            candidate
                .save(&st.manifest_path)
                .map_err(|e| v1_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            *m = candidate.clone();
            let _ = st.guard.reload(&st.engine.home, &candidate);
            let msg = format!("Removed market source `{}`", id);
            let _ = st.engine.db.log_audit(
                "market_source",
                "web_v1",
                &format!("market_sources.{}", id),
                &msg,
                0.0,
                true,
            );
            msg
        };
        build_command_response(&st, "sources.delete", msg, None, false)
    })
    .await
}

pub async fn api_v1_generations_rollback(
    headers: HeaderMap,
    State(st): State<Arc<AppState>>,
    Json(req): Json<RollbackReq>,
) -> Response {
    if let Err(resp) = check_write_auth(&headers) {
        return resp;
    }
    let dry_run = req.dry_run.unwrap_or(false);

    run_blocking_v1(move || {
        let rep = st
            .engine
            .rollback_filtered(req.snapshot_id.as_deref(), None, None, dry_run)
            .map_err(|e| {
                let msg = e.to_string();
                let code = if msg.contains("no snapshots found") {
                    StatusCode::BAD_REQUEST
                } else {
                    StatusCode::INTERNAL_SERVER_ERROR
                };
                v1_error(code, msg)
            })?;
        if !dry_run {
            let reloaded = sync_manifest_from_disk(&st);
            let _ = st.guard.reload(&st.engine.home, &reloaded);
        }
        let msg = format!(
            "Rolled back {} file(s) from generation `{}` (dry_run={})",
            rep.restored_files, rep.snapshot_id, dry_run
        );
        build_command_response(
            &st,
            "generations.rollback",
            msg,
            Some(rep.snapshot_id),
            false,
        )
    })
    .await
}

pub async fn api_v1_generations_gc(
    headers: HeaderMap,
    State(st): State<Arc<AppState>>,
    Json(req): Json<GcReq>,
) -> Response {
    if let Err(resp) = check_write_auth(&headers) {
        return resp;
    }
    let keep = req.keep_snapshots.unwrap_or(10);
    let dry_run = req.dry_run.unwrap_or(false);

    run_blocking_v1(move || {
        let rep = st
            .engine
            .gc(keep, dry_run)
            .map_err(|e| v1_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        let msg = format!(
            "GC pruned {} snapshot(s), removed {} blob(s), reclaimed {} bytes (dry_run={})",
            rep.pruned_snapshots, rep.removed_blobs, rep.reclaimed_bytes, rep.dry_run
        );
        build_command_response(&st, "generations.gc", msg, None, false)
    })
    .await
}

pub async fn api_v1_apply(headers: HeaderMap, State(st): State<Arc<AppState>>) -> Response {
    if let Err(resp) = check_write_auth(&headers) {
        return resp;
    }

    run_blocking_v1(move || {
        let m = sync_manifest_from_disk(&st);
        let prev = fs::read_to_string(&st.manifest_path).ok();
        let rep = st
            .engine
            .apply_with_prev_manifest(&m, "v1_apply", prev.as_deref())
            .map_err(|e| {
                let msg = e.to_string();
                let code = if msg.contains("manifest validation failed") {
                    StatusCode::BAD_REQUEST
                } else {
                    StatusCode::INTERNAL_SERVER_ERROR
                };
                v1_error(code, msg)
            })?;
        let _ = st.guard.reload(&st.engine.home, &m);
        let msg = format!(
            "Applied {} target(s) ({} noop)",
            rep.applied_count, rep.noop_count
        );
        build_command_response(&st, "apply", msg, rep.snapshot_id, false)
    })
    .await
}

pub async fn api_v1_manifest_toml_put(
    headers: HeaderMap,
    State(st): State<Arc<AppState>>,
    Json(req): Json<ManifestTomlReq>,
) -> Response {
    if let Err(resp) = check_write_auth(&headers) {
        return resp;
    }
    let parsed: EnvManifest = match toml::from_str(&req.toml) {
        Ok(m) => m,
        Err(e) => {
            return v1_error(
                StatusCode::BAD_REQUEST,
                format!("TOML syntax error: {}", e),
            );
        }
    };
    if let Err(resp) = validate_blocking_manifest(&parsed) {
        return resp;
    }

    let apply_now = req.apply.unwrap_or(false);
    let raw_toml = req.toml;
    let expected_rev = req.expected_revision.clone();

    run_blocking_v1(move || {
        let (prev_toml, snapshot_id) = {
            let mut m = st.manifest.lock().unwrap();
            sync_manifest_locked(&st, &mut m);
            check_expected_revision(expected_rev.as_deref(), &m)?;
            let prev = fs::read_to_string(&st.manifest_path).ok();
            write_toml_atomic(&st.manifest_path, &raw_toml)
                .map_err(|e| v1_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            *m = parsed.clone();
            (prev, None::<String>)
        };

        let snap = if apply_now {
            apply_saved_manifest(&st, prev_toml.as_deref(), &parsed, "v1_manifest_put")?
        } else {
            snapshot_id
        };

        let _ = st.engine.db.log_audit(
            "manifest_toml",
            "web_v1",
            "env.toml",
            &format!("Saved env.toml (applied={})", apply_now),
            0.0,
            true,
        );
        let msg = if apply_now {
            "Saved and applied env.toml".to_string()
        } else {
            "Saved env.toml".to_string()
        };
        build_command_response(&st, "manifest.toml", msg, snap, false)
    })
    .await
}

pub async fn api_v1_guard_action(
    headers: HeaderMap,
    State(st): State<Arc<AppState>>,
    AxumPath(action): AxumPath<String>,
    body: Bytes,
) -> Response {
    if let Err(resp) = check_write_auth(&headers) {
        return resp;
    }
    let req: GuardActionReq = if body.iter().all(|b| b.is_ascii_whitespace()) {
        GuardActionReq::default()
    } else {
        match serde_json::from_slice(&body) {
            Ok(r) => r,
            Err(e) => {
                return v1_error(
                    StatusCode::BAD_REQUEST,
                    format!("invalid guard action payload: {}", e),
                );
            }
        }
    };

    let action = action.trim().to_string();
    let msg = match action.as_str() {
        "pause" => {
            st.guard.pause(req.duration_secs.map(Duration::from_secs));
            match req.duration_secs {
                Some(s) => format!("Drift guard paused for {}s", s),
                None => "Drift guard paused indefinitely".into(),
            }
        }
        "resume" => {
            st.guard.resume();
            "Drift guard resumed".into()
        }
        "reset_breakers" => {
            let cleared = st.guard.reset_breakers();
            format!("Cleared {} tripped circuit breaker(s)", cleared)
        }
        _ => {
            return v1_error(
                StatusCode::NOT_FOUND,
                format!("unknown guard action `{}`", action),
            );
        }
    };
    let command = format!("guard.{}", action);

    run_blocking_v1(move || build_command_response(&st, &command, msg, None, false)).await
}

pub async fn api_v1_proposal_approve(
    headers: HeaderMap,
    State(st): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if let Err(resp) = check_write_auth(&headers) {
        return resp;
    }
    let id = id.trim().to_string();
    run_blocking_v1(move || {
        let row = st
            .engine
            .db
            .get_proposal(&id)
            .map_err(|e| v1_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
            .ok_or_else(|| v1_error(StatusCode::NOT_FOUND, format!("unknown proposal `{}`", id)))?;
        if row.status != "pending" {
            return Err(v1_error(
                StatusCode::BAD_REQUEST,
                format!("proposal `{}` is already `{}`", id, row.status),
            ));
        }

        let payload: serde_json::Value =
            serde_json::from_str(&row.payload_json).unwrap_or_else(|_| serde_json::json!({}));
        let action = payload
            .get("action")
            .and_then(|v| v.as_str())
            .unwrap_or(row.action.as_str());
        let server = payload
            .get("server")
            .and_then(|v| v.as_str())
            .unwrap_or(row.target_id.as_str())
            .to_string();
        let pin_hotbar = payload
            .get("pin_hotbar")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let snap = {
            let mut m = st.manifest.lock().unwrap();
            sync_manifest_locked(&st, &mut m);
            let prev = fs::read_to_string(&st.manifest_path).ok();
            let mut candidate = m.clone();
            match action {
                "optimize_working_set" => {
                    if let Some(arr) = payload.get("recommended_hotbar").and_then(|v| v.as_array()) {
                        let next_hotbar: Vec<String> = arr
                            .iter()
                            .filter_map(|x| x.as_str().map(str::to_string))
                            .collect();
                        candidate.gateway.hotbar = next_hotbar.clone();
                        if let Some(agent) = candidate.agent.as_mut() {
                            agent.pinned = next_hotbar;
                        }
                    }
                    if let Some(arr) = payload.get("promote_skills").and_then(|v| v.as_array()) {
                        for sk in arr.iter().filter_map(|x| x.as_str()) {
                            set_skill_enabled_in_manifest(&mut candidate, sk, true);
                        }
                    }
                    if let Some(arr) = payload.get("evict_skills").and_then(|v| v.as_array()) {
                        for sk in arr.iter().filter_map(|x| x.as_str()) {
                            set_skill_enabled_in_manifest(&mut candidate, sk, false);
                        }
                    }
                }
                "disable" => {
                    if let Some(s) = candidate.mcp_servers.get_mut(&server) {
                        s.enabled = false;
                    }
                    candidate.gateway.hotbar.retain(|h| h != &server);
                }
                "remove" => {
                    candidate.mcp_servers.remove(&server);
                    candidate.gateway.hotbar.retain(|h| h != &server);
                }
                _ => {
                    if let Some(spec_val) = payload.get("spec").filter(|v| !v.is_null()) {
                        if let Ok(spec) = serde_json::from_value::<McpServerSpec>(spec_val.clone()) {
                            candidate.mcp_servers.insert(server.clone(), spec);
                        }
                    } else if let Some(s) = candidate.mcp_servers.get_mut(&server) {
                        s.enabled = true;
                    }
                    ensure_mcp_in_active_profile(&mut candidate, &server);
                    if pin_hotbar && !candidate.gateway.hotbar.iter().any(|h| h == &server) {
                        candidate.gateway.hotbar.push(server.clone());
                    }
                }
            }
            let msg = format!("Approved proposal `{}` ({} `{}`)", id, action, server);
            commit_manifest_change(
                &st,
                &mut m,
                candidate,
                prev.as_deref(),
                &format!("v1_proposal_approve:{}", id),
                "proposal_approve",
                &format!("proposals.{}", id),
                &msg,
            )?
        };
        let _ = st.engine.db.update_proposal_status(&id, "approved");
        build_command_response(
            &st,
            "proposals.approve",
            format!("Approved proposal `{}` ({} `{}`)", id, action, server),
            snap,
            false,
        )
    })
    .await
}

pub async fn api_v1_proposal_reject(
    headers: HeaderMap,
    State(st): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if let Err(resp) = check_write_auth(&headers) {
        return resp;
    }
    let id = id.trim().to_string();
    run_blocking_v1(move || {
        let updated = st
            .engine
            .db
            .update_proposal_status(&id, "rejected")
            .map_err(|e| v1_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        if !updated {
            return Err(v1_error(
                StatusCode::NOT_FOUND,
                format!("unknown proposal `{}`", id),
            ));
        }
        let _ = st.engine.db.log_audit(
            "proposal_reject",
            "web_v1",
            &format!("proposals.{}", id),
            &format!("Rejected proposal `{}`", id),
            0.0,
            false,
        );
        build_command_response(
            &st,
            "proposals.reject",
            format!("Rejected proposal `{}`", id),
            None,
            false,
        )
    })
    .await
}

pub async fn api_v1_lease_revoke(
    headers: HeaderMap,
    State(st): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if let Err(resp) = check_write_auth(&headers) {
        return resp;
    }
    let id = id.trim().to_string();
    run_blocking_v1(move || {
        let deleted = st
            .engine
            .db
            .delete_session_lease(&id)
            .map_err(|e| v1_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        if !deleted {
            return Err(v1_error(
                StatusCode::NOT_FOUND,
                format!("unknown session lease `{}`", id),
            ));
        }
        let _ = st.engine.db.log_audit(
            "lease_revoke",
            "web_v1",
            &format!("leases.{}", id),
            &format!("Revoked session lease `{}`", id),
            0.0,
            false,
        );
        build_command_response(
            &st,
            "leases.revoke",
            format!("Revoked session lease `{}`", id),
            None,
            false,
        )
    })
    .await
}

pub async fn api_v1_lease_promote(
    headers: HeaderMap,
    State(st): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if let Err(resp) = check_write_auth(&headers) {
        return resp;
    }
    let id = id.trim().to_string();
    run_blocking_v1(move || {
        let row = st
            .engine
            .db
            .get_session_lease(&id)
            .map_err(|e| v1_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
            .ok_or_else(|| {
                v1_error(StatusCode::NOT_FOUND, format!("unknown session lease `{}`", id))
            })?;
        let spec: McpServerSpec = serde_json::from_str(&row.spec_json).map_err(|e| {
            v1_error(
                StatusCode::BAD_REQUEST,
                format!("invalid lease spec for `{}`: {}", id, e),
            )
        })?;
        let snap = {
            let mut m = st.manifest.lock().unwrap();
            sync_manifest_locked(&st, &mut m);
            let prev = fs::read_to_string(&st.manifest_path).ok();
            let mut candidate = m.clone();
            candidate.mcp_servers.insert(row.equipment_id.clone(), spec);
            ensure_mcp_in_active_profile(&mut candidate, &row.equipment_id);
            if row.pin_hotbar && !candidate.gateway.hotbar.iter().any(|h| h == &row.equipment_id) {
                candidate.gateway.hotbar.push(row.equipment_id.clone());
            }
            let msg = format!("Promoted lease `{}` to persistent env.toml", row.equipment_id);
            commit_manifest_change(
                &st,
                &mut m,
                candidate,
                prev.as_deref(),
                &format!("v1_lease_promote:{}", row.equipment_id),
                "lease_promote",
                &format!("mcp_servers.{}", row.equipment_id),
                &msg,
            )?
        };
        let _ = st.engine.db.delete_session_lease(&id);
        build_command_response(
            &st,
            "leases.promote",
            format!("Promoted lease `{}` to persistent env.toml", row.equipment_id),
            snap,
            false,
        )
    })
    .await
}

// ============================================================================
// Workspace / Repo Visual Governance Endpoints (/api/v1/workspaces)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspacesStateResponse {
    pub workspaces: Vec<WorkspaceInspection>,
    pub available_profiles: Vec<String>,
    pub aoci_binary: Option<String>,
    pub pstack_global: PstackGlobalStatus,
}

#[derive(Debug, Deserialize)]
pub struct WorkspaceUpsertReq {
    #[serde(default)]
    pub id: Option<String>,
    pub path: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub profile: Option<String>,
    #[serde(default)]
    pub aoci: Option<bool>,
    #[serde(default)]
    pub hooks: Option<bool>,
    #[serde(default)]
    pub project_mcp: Option<bool>,
    #[serde(default)]
    pub docs_scaffold: Option<bool>,
    #[serde(default)]
    pub matt: Option<bool>,
}

#[derive(Debug, Deserialize, Default)]
pub struct WorkspaceBootstrapReq {
    #[serde(default)]
    pub path: Option<String>,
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
    pub matt_tracker: Option<String>,
    #[serde(default)]
    pub matt_include_triage: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct WorkspaceAociReq {
    pub action: String, // "init_scan" | "scan" | "verify"
    #[serde(default)]
    pub path: Option<String>,
}

fn build_workspaces_state(st: &AppState) -> WorkspacesStateResponse {
    let manifest = sync_manifest_from_disk(st);
    let workspaces = list_and_discover_workspaces(&st.engine.home, &manifest);
    let mut available_profiles: Vec<String> = manifest.profiles.keys().cloned().collect();
    if !available_profiles.iter().any(|p| p == &manifest.active_profile) {
        available_profiles.push(manifest.active_profile.clone());
    }
    available_profiles.sort();
    let aoci_binary = find_aoci_binary(&st.engine.home).map(|p| p.to_string_lossy().to_string());
    let pstack_global = inspect_pstack_global(&st.engine.home);
    WorkspacesStateResponse {
        workspaces,
        available_profiles,
        aoci_binary,
        pstack_global,
    }
}

pub async fn api_v1_workspaces_list(State(st): State<Arc<AppState>>) -> Response {
    match tokio::task::spawn_blocking(move || build_workspaces_state(&st)).await {
        Ok(res) => Json(res).into_response(),
        Err(e) => v1_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn api_v1_workspace_upsert(
    headers: HeaderMap,
    State(st): State<Arc<AppState>>,
    Json(req): Json<WorkspaceUpsertReq>,
) -> Response {
    if let Err(resp) = check_write_auth(&headers) {
        return resp;
    }
    let raw_path = req.path.trim().to_string();
    if raw_path.is_empty() {
        return v1_error(StatusCode::BAD_REQUEST, "workspace `path` cannot be empty");
    }
    match tokio::task::spawn_blocking(move || -> std::result::Result<serde_json::Value, Response> {
        let expanded = expand_home(&raw_path, &st.engine.home);
        let canonical = fs::canonicalize(&expanded).unwrap_or(expanded);
        if !canonical.is_dir() {
            return Err(v1_error(
                StatusCode::BAD_REQUEST,
                format!("workspace directory does not exist: {}", canonical.display()),
            ));
        }

        let ws_id = req
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| slugify_workspace_id(&canonical));

        let snap = {
            let mut m = st.manifest.lock().unwrap();
            sync_manifest_locked(&st, &mut m);
            let prev = fs::read_to_string(&st.manifest_path).ok();
            let mut candidate = m.clone();
            let existing = candidate.workspaces.get(&ws_id).cloned();
            let profile = req
                .profile
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| existing.as_ref().map(|e| e.profile.clone()))
                .unwrap_or_else(|| candidate.active_profile.clone());

            let rule = WorkspaceRule {
                path_prefix: canonical.to_string_lossy().to_string(),
                profile,
                git_remote_contains: existing.as_ref().and_then(|e| e.git_remote_contains.clone()),
                name: req
                    .name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .or_else(|| existing.as_ref().and_then(|e| e.name.clone())),
                aoci: req.aoci.unwrap_or_else(|| existing.as_ref().map(|e| e.aoci).unwrap_or(true)),
                hooks: req.hooks.unwrap_or_else(|| existing.as_ref().map(|e| e.hooks).unwrap_or(true)),
                project_mcp: req
                    .project_mcp
                    .unwrap_or_else(|| existing.as_ref().map(|e| e.project_mcp).unwrap_or(true)),
                docs_scaffold: req
                    .docs_scaffold
                    .unwrap_or_else(|| existing.as_ref().map(|e| e.docs_scaffold).unwrap_or(true)),
                matt: req
                    .matt
                    .unwrap_or_else(|| existing.as_ref().map(|e| e.matt).unwrap_or(false)),
            };
            candidate.workspaces.insert(ws_id.clone(), rule);
            let msg = format!("Registered workspace `{}` ({})", ws_id, canonical.display());
            commit_manifest_change(
                &st,
                &mut m,
                candidate,
                prev.as_deref(),
                &format!("v1_workspace_upsert:{}", ws_id),
                "workspace_upsert",
                &format!("workspaces.{}", ws_id),
                &msg,
            )?
        };
        let state_out = build_workspaces_state(&st);
        Ok(serde_json::json!({
            "ok": true,
            "workspace_id": ws_id,
            "snapshot_id": snap,
            "state": state_out,
        }))
    })
    .await
    {
        Ok(Ok(val)) => Json(val).into_response(),
        Ok(Err(resp)) => resp,
        Err(e) => v1_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn api_v1_workspace_delete(
    headers: HeaderMap,
    State(st): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if let Err(resp) = check_write_auth(&headers) {
        return resp;
    }
    let id = id.trim().to_string();
    match tokio::task::spawn_blocking(move || -> std::result::Result<serde_json::Value, Response> {
        let snap = {
            let mut m = st.manifest.lock().unwrap();
            sync_manifest_locked(&st, &mut m);
            if !m.workspaces.contains_key(&id) {
                return Err(v1_error(
                    StatusCode::NOT_FOUND,
                    format!("workspace `{}` is not registered in env.toml", id),
                ));
            }
            let prev = fs::read_to_string(&st.manifest_path).ok();
            let mut candidate = m.clone();
            candidate.workspaces.remove(&id);
            let msg = format!("Unregistered workspace `{}` from env.toml", id);
            commit_manifest_change(
                &st,
                &mut m,
                candidate,
                prev.as_deref(),
                &format!("v1_workspace_delete:{}", id),
                "workspace_delete",
                &format!("workspaces.{}", id),
                &msg,
            )?
        };
        let state_out = build_workspaces_state(&st);
        Ok(serde_json::json!({
            "ok": true,
            "workspace_id": id,
            "snapshot_id": snap,
            "state": state_out,
        }))
    })
    .await
    {
        Ok(Ok(val)) => Json(val).into_response(),
        Ok(Err(resp)) => resp,
        Err(e) => v1_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

fn resolve_workspace_dir_and_rule(
    st: &AppState,
    manifest: &EnvManifest,
    id: &str,
    explicit_path: Option<&str>,
) -> std::result::Result<(std::path::PathBuf, Option<WorkspaceRule>), Response> {
    if let Some(rule) = manifest.workspaces.get(id) {
        let dir = expand_home(&rule.path_prefix, &st.engine.home);
        return Ok((dir, Some(rule.clone())));
    }
    if let Some(p) = explicit_path.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok((expand_home(p, &st.engine.home), None));
    }
    for ws in list_and_discover_workspaces(&st.engine.home, manifest) {
        if ws.id == id {
            return Ok((std::path::PathBuf::from(ws.path), None));
        }
    }
    Err(v1_error(
        StatusCode::NOT_FOUND,
        format!("unknown workspace `{}`", id),
    ))
}

pub async fn api_v1_workspace_bootstrap(
    headers: HeaderMap,
    State(st): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<WorkspaceBootstrapReq>,
) -> Response {
    if let Err(resp) = check_write_auth(&headers) {
        return resp;
    }
    let id = id.trim().to_string();
    match tokio::task::spawn_blocking(move || -> std::result::Result<serde_json::Value, Response> {
        let manifest = sync_manifest_from_disk(&st);
        let (dir, rule) =
            resolve_workspace_dir_and_rule(&st, &manifest, &id, req.path.as_deref())?;
        let opts = WorkspaceBootstrapOpts {
            docs_scaffold: req.docs_scaffold,
            hooks: req.hooks,
            project_mcp: req.project_mcp,
            aoci: req.aoci,
            matt_skills: req.matt_skills,
            matt_tracker: req.matt_tracker,
            matt_include_triage: req.matt_include_triage,
        };
        let report =
            bootstrap_workspace(&st.engine.home, &id, &dir, rule.as_ref(), &manifest, &opts)
                .map_err(|e| v1_error(StatusCode::BAD_REQUEST, e.to_string()))?;
        let _ = st.engine.db.log_audit(
            "workspace_bootstrap",
            "web_console",
            &report.path,
            &format!("actions={:?}", report.actions_taken),
            0.0,
            true,
        );
        let state_out = build_workspaces_state(&st);
        Ok(serde_json::json!({
            "ok": true,
            "report": report,
            "state": state_out,
        }))
    })
    .await
    {
        Ok(Ok(val)) => Json(val).into_response(),
        Ok(Err(resp)) => resp,
        Err(e) => v1_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn api_v1_workspace_aoci(
    headers: HeaderMap,
    State(st): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<WorkspaceAociReq>,
) -> Response {
    if let Err(resp) = check_write_auth(&headers) {
        return resp;
    }
    let id = id.trim().to_string();
    match tokio::task::spawn_blocking(move || -> std::result::Result<serde_json::Value, Response> {
        let manifest = sync_manifest_from_disk(&st);
        let (dir, rule) =
            resolve_workspace_dir_and_rule(&st, &manifest, &id, req.path.as_deref())?;
        let report = run_workspace_aoci_action(
            &st.engine.home,
            &id,
            &dir,
            rule.as_ref(),
            &manifest,
            req.action.trim(),
        )
        .map_err(|e| v1_error(StatusCode::BAD_REQUEST, e.to_string()))?;
        let _ = st.engine.db.log_audit(
            "workspace_aoci",
            "web_console",
            &dir.to_string_lossy(),
            &format!("action={} ok={}", report.action, report.ok),
            0.0,
            report.ok,
        );
        let state_out = build_workspaces_state(&st);
        Ok(serde_json::json!({
            "ok": report.ok,
            "report": report,
            "state": state_out,
        }))
    })
    .await
    {
        Ok(Ok(val)) => Json(val).into_response(),
        Ok(Err(resp)) => resp,
        Err(e) => v1_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn api_v1_pstack_sync(
    headers: HeaderMap,
    State(st): State<Arc<AppState>>,
) -> Response {
    if let Err(resp) = check_write_auth(&headers) {
        return resp;
    }
    match tokio::task::spawn_blocking(move || -> std::result::Result<serde_json::Value, Response> {
        let pstack = sync_pstack_global(&st.engine.home)
            .map_err(|e| v1_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        let _ = st.engine.db.log_audit(
            "pstack_sync",
            "web_console",
            "~/.agents/pstack-models.md",
            &format!("synced={}", pstack.synced),
            0.0,
            true,
        );
        let state_out = build_workspaces_state(&st);
        Ok(serde_json::json!({
            "ok": true,
            "pstack_global": pstack,
            "state": state_out,
        }))
    })
    .await
    {
        Ok(Ok(val)) => Json(val).into_response(),
        Ok(Err(resp)) => resp,
        Err(e) => v1_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

// ============================================================================
// Prompt Launchpad & Agent Control Port Endpoints (/api/v1/launchpad/*)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomSlashCommandInfo {
    pub name: String,
    pub description: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LaunchpadStatusResponse {
    pub ls_connected: bool,
    pub ls_address: Option<String>,
    pub agy_binary: Option<String>,
    pub custom_commands: Vec<CustomSlashCommandInfo>,
}

#[derive(Debug, Deserialize)]
pub struct LaunchpadDispatchReq {
    #[serde(default)]
    pub title: Option<String>,
    pub prompt: String,
    #[serde(default)]
    pub repo_path: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub dry_run: bool,
}

fn find_agy_binary(home: &Path) -> Option<String> {
    let local = home.join(".local/bin/agy");
    if local.is_file() {
        return Some(local.to_string_lossy().to_string());
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for seg in path_var.split(':') {
            let cand = Path::new(seg).join("agy");
            if cand.is_file() {
                return Some(cand.to_string_lossy().to_string());
            }
        }
    }
    None
}

fn scan_custom_slash_commands(home: &Path) -> Vec<CustomSlashCommandInfo> {
    let skills_dir = home.join(".gemini/config/skills");
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(&skills_dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let skill_md = dir.join("SKILL.md");
        if !skill_md.is_file() {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&skill_md) else {
            continue;
        };
        let fallback_name = entry.file_name().to_string_lossy().to_string();
        let mut name = fallback_name.clone();
        let mut desc = String::new();
        if let Some(rest) = raw.strip_prefix("---\n") {
            if let Some((fm, _)) = rest.split_once("\n---") {
                for line in fm.lines() {
                    let t = line.trim();
                    if let Some(v) = t.strip_prefix("name:") {
                        let cleaned = v.trim().trim_matches('"').trim_matches('\'');
                        if !cleaned.is_empty() {
                            name = cleaned.to_string();
                        }
                    } else if let Some(v) = t.strip_prefix("description:") {
                        desc = v.trim().trim_matches('"').trim_matches('\'').to_string();
                    }
                }
            }
        }
        out.push(CustomSlashCommandInfo {
            name,
            description: desc,
            path: skill_md.to_string_lossy().to_string(),
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn shell_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

pub async fn api_v1_launchpad_status(State(st): State<Arc<AppState>>) -> Response {
    match tokio::task::spawn_blocking(move || {
        let ls_addr = std::env::var("ANTIGRAVITY_LS_ADDRESS")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let has_csrf = std::env::var("ANTIGRAVITY_CSRF_TOKEN")
            .ok()
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);
        LaunchpadStatusResponse {
            ls_connected: ls_addr.is_some() && has_csrf,
            ls_address: ls_addr,
            agy_binary: find_agy_binary(&st.engine.home),
            custom_commands: scan_custom_slash_commands(&st.engine.home),
        }
    })
    .await
    {
        Ok(res) => Json(res).into_response(),
        Err(e) => v1_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn api_v1_launchpad_dispatch(
    headers: HeaderMap,
    State(st): State<Arc<AppState>>,
    Json(req): Json<LaunchpadDispatchReq>,
) -> Response {
    if let Err(resp) = check_write_auth(&headers) {
        return resp;
    }
    let prompt = req.prompt.trim().to_string();
    if prompt.is_empty() {
        return v1_error(StatusCode::BAD_REQUEST, "`prompt` cannot be empty");
    }
    match tokio::task::spawn_blocking(move || -> std::result::Result<serde_json::Value, Response> {
        let agy_bin = find_agy_binary(&st.engine.home).unwrap_or_else(|| "agy".to_string());
        let effort = req
            .effort
            .as_deref()
            .map(str::trim)
            .filter(|s| matches!(*s, "low" | "medium" | "high" | "xhigh" | "max"))
            .unwrap_or("high");
        let mode = req
            .mode
            .as_deref()
            .map(str::trim)
            .filter(|s| matches!(*s, "accept-edits" | "auto" | "plan"))
            .unwrap_or("auto");
        let repo_prefix = req
            .repo_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|p| format!("cd {} && ", shell_single_quote(p)))
            .unwrap_or_default();
        let cli_command = format!(
            "{}{} --effort {} --mode {} -i {}",
            repo_prefix,
            agy_bin,
            effort,
            mode,
            shell_single_quote(&prompt)
        );

        let ls_addr = std::env::var("ANTIGRAVITY_LS_ADDRESS")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let csrf = std::env::var("ANTIGRAVITY_CSRF_TOKEN")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let project_id = std::env::var("ANTIGRAVITY_PROJECT_ID")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        if !req.dry_run {
        if let (Some(addr), Some(token)) = (ls_addr, csrf) {
            let url = format!("http://{}/product.v1.ConversationService/CreateConversation", addr);
            let mut body = serde_json::json!({
                "title": req.title.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("Plinth Launchpad"),
                "model": req.model.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("pro"),
                "tags": ["plinth-launchpad"],
                "prompt": [{ "text": prompt }],
            });
            if let Some(pid) = project_id {
                body["projectId"] = serde_json::Value::String(pid);
            }
            let out = std::process::Command::new("curl")
                .args([
                    "-fsSL",
                    "--connect-timeout",
                    "3",
                    "--max-time",
                    "8",
                    "-X",
                    "POST",
                    "-H",
                    "Content-Type: application/json",
                    "-H",
                    "Connect-Protocol-Version: 1",
                    "-H",
                    &format!("x-antigravity-csrf-token: {}", token),
                    "-d",
                    &body.to_string(),
                    &url,
                ])
                .output();

            if let Ok(o) = out {
                if o.status.success() {
                    let parsed: serde_json::Value =
                        serde_json::from_slice(&o.stdout).unwrap_or_else(|_| serde_json::json!({}));
                    let conv_id = parsed
                        .pointer("/conversation/conversationId")
                        .or_else(|| parsed.pointer("/conversation/id"))
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                    let _ = st.engine.db.log_audit(
                        "launchpad_dispatch",
                        "web_console",
                        "antigravity_ls",
                        &format!("created conversation {:?}", conv_id),
                        0.0,
                        true,
                    );
                    return Ok(serde_json::json!({
                        "ok": true,
                        "launched": true,
                        "conversation_id": conv_id,
                        "cli_command": cli_command,
                        "message": "已通过 Antigravity ConversationService 端口拉起新会话",
                    }));
                }
            }
        }
        }

        Ok(serde_json::json!({
            "ok": true,
            "launched": false,
            "conversation_id": serde_json::Value::Null,
            "cli_command": cli_command,
            "message": "当前守护进程未绑定 LS 令牌，已生成可直接运行的 agy 启动命令",
        }))
    })
    .await
    {
        Ok(Ok(val)) => Json(val).into_response(),
        Ok(Err(resp)) => resp,
        Err(e) => v1_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}
