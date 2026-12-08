use crate::{AgentProposalRow, EnvManifest, SkillTraceRow, StateDb, ToolTraceRow};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkingSetServerStat {
    pub server_name: String,
    pub total_calls: usize,
    pub hotbar_hits: usize,
    pub cold_misses: usize,
    pub lease_calls: usize,
    pub currently_in_hotbar: bool,
    pub top_tools: Vec<(String, usize)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkingSetSkillStat {
    pub skill_name: String,
    pub total_reads: usize,
    pub active_hits: usize,
    pub cold_misses: usize,
    pub currently_active: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SkillWorkingSetReport {
    pub total_reads: usize,
    pub active_hits: usize,
    pub cold_misses: usize,
    pub cold_miss_rate: f64,
    pub thrashing_detected: bool,
    pub current_active_skills: Vec<String>,
    pub promote_skills: Vec<String>,
    pub evict_skills: Vec<String>,
    pub recommended_skills: Vec<String>,
    pub per_skill: Vec<WorkingSetSkillStat>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkingSetReport {
    pub window_days: u64,
    pub min_promote_hits: usize,
    pub total_invocations: usize,
    pub hotbar_hits: usize,
    pub cold_misses: usize,
    pub cold_miss_rate: f64,
    pub thrashing_detected: bool,
    pub current_hotbar: Vec<String>,
    pub promote_to_hotbar: Vec<String>,
    pub evict_from_hotbar: Vec<String>,
    pub recommended_hotbar: Vec<String>,
    pub per_server: Vec<WorkingSetServerStat>,
    #[serde(default)]
    pub skills: SkillWorkingSetReport,
}

impl WorkingSetReport {
    pub fn has_recommendations(&self) -> bool {
        !self.promote_to_hotbar.is_empty()
            || !self.evict_from_hotbar.is_empty()
            || !self.skills.promote_skills.is_empty()
            || !self.skills.evict_skills.is_empty()
    }
}

/// Backward-compatible MCP-only helper delegating to `analyze_full_working_set`.
pub fn analyze_working_set(
    manifest: &EnvManifest,
    traces: &[ToolTraceRow],
    window_days: u64,
    min_promote_hits: usize,
) -> WorkingSetReport {
    analyze_full_working_set(manifest, traces, &[], &[], window_days, min_promote_hits)
}

/// Analyze historical MCP tool & Skill invocation traces to detect Working-Set Thrashing
/// (excessive cold misses requiring repeated search/invoke or vault lookups) and compute
/// data-driven hotbar & active-skill promotion/eviction recommendations.
pub fn analyze_full_working_set(
    manifest: &EnvManifest,
    tool_traces: &[ToolTraceRow],
    skill_traces: &[SkillTraceRow],
    active_skills_on_disk: &[String],
    window_days: u64,
    min_promote_hits: usize,
) -> WorkingSetReport {
    let min_hits = min_promote_hits.max(1);
    let current_hotbar = manifest.gateway.hotbar.clone();
    let hotbar_set: BTreeSet<&str> = current_hotbar.iter().map(String::as_str).collect();
    let protected_set: BTreeSet<&str> = manifest
        .agent_api
        .protected_mcps
        .iter()
        .map(String::as_str)
        .collect();
    let active_servers: BTreeSet<String> = manifest
        .resolved(None)
        .mcp_servers
        .into_iter()
        .filter(|(name, spec)| spec.enabled && name != "plinth")
        .map(|(name, _)| name)
        .collect();

    #[derive(Default)]
    struct Acc {
        total_calls: usize,
        hotbar_hits: usize,
        cold_misses: usize,
        lease_calls: usize,
        tools: BTreeMap<String, usize>,
    }

    let mut stats: BTreeMap<String, Acc> = BTreeMap::new();
    let mut total_invocations = 0usize;
    let mut hotbar_hits = 0usize;
    let mut cold_misses = 0usize;

    for row in tool_traces {
        total_invocations += 1;
        if row.was_cold_miss {
            cold_misses += 1;
        } else {
            hotbar_hits += 1;
        }
        let acc = stats.entry(row.server_name.clone()).or_default();
        acc.total_calls += 1;
        if row.was_cold_miss {
            acc.cold_misses += 1;
        } else {
            acc.hotbar_hits += 1;
        }
        if row.via_lease {
            acc.lease_calls += 1;
        }
        *acc.tools.entry(row.tool_name.clone()).or_insert(0) += 1;
    }

    let cold_miss_rate = if total_invocations == 0 {
        0.0
    } else {
        (cold_misses as f64) / (total_invocations as f64)
    };
    let thrashing_detected = cold_misses >= 3 && cold_miss_rate >= 0.35;

    let mut per_server: Vec<WorkingSetServerStat> = stats
        .into_iter()
        .map(|(server_name, acc)| {
            let mut top_tools: Vec<(String, usize)> = acc.tools.into_iter().collect();
            top_tools.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            top_tools.truncate(5);
            WorkingSetServerStat {
                currently_in_hotbar: hotbar_set.contains(server_name.as_str()),
                server_name,
                total_calls: acc.total_calls,
                hotbar_hits: acc.hotbar_hits,
                cold_misses: acc.cold_misses,
                lease_calls: acc.lease_calls,
                top_tools,
            }
        })
        .collect();
    per_server.sort_by(|a, b| {
        b.total_calls
            .cmp(&a.total_calls)
            .then_with(|| a.server_name.cmp(&b.server_name))
    });

    let mut promote_to_hotbar: Vec<String> = per_server
        .iter()
        .filter(|s| {
            !s.currently_in_hotbar
                && s.cold_misses >= min_hits
                && active_servers.contains(&s.server_name)
        })
        .map(|s| s.server_name.clone())
        .collect();

    let called_servers: BTreeSet<&str> = per_server
        .iter()
        .filter(|s| s.total_calls > 0)
        .map(|s| s.server_name.as_str())
        .collect();
    let evict_from_hotbar: Vec<String> = if total_invocations >= 5 {
        current_hotbar
            .iter()
            .filter(|srv| {
                !protected_set.contains(srv.as_str()) && !called_servers.contains(srv.as_str())
            })
            .cloned()
            .collect()
    } else {
        Vec::new()
    };

    let evict_set: BTreeSet<&str> = evict_from_hotbar.iter().map(String::as_str).collect();
    let mut recommended_hotbar: Vec<String> = current_hotbar
        .iter()
        .filter(|srv| !evict_set.contains(srv.as_str()))
        .cloned()
        .collect();
    for srv in &promote_to_hotbar {
        if !recommended_hotbar.iter().any(|h| h == srv) {
            recommended_hotbar.push(srv.clone());
        }
    }
    promote_to_hotbar.sort();

    // --- Skill-level Trace Mining ---
    let mut current_active_skills: Vec<String> = if !active_skills_on_disk.is_empty() {
        active_skills_on_disk.to_vec()
    } else {
        manifest
            .skills
            .enabled
            .iter()
            .filter(|s| s.as_str() != "*" && !manifest.skills.disabled.iter().any(|d| d == *s))
            .cloned()
            .collect()
    };
    current_active_skills.sort();
    current_active_skills.dedup();
    let active_skill_set: BTreeSet<&str> =
        current_active_skills.iter().map(String::as_str).collect();

    #[derive(Default)]
    struct SkillAcc {
        total_reads: usize,
        active_hits: usize,
        cold_misses: usize,
    }
    let mut skill_stats: BTreeMap<String, SkillAcc> = BTreeMap::new();
    let mut total_skill_reads = 0usize;
    let mut skill_active_hits = 0usize;
    let mut skill_cold_misses = 0usize;

    for row in skill_traces {
        total_skill_reads += 1;
        if row.was_cold_miss {
            skill_cold_misses += 1;
        } else {
            skill_active_hits += 1;
        }
        let acc = skill_stats.entry(row.skill_name.clone()).or_default();
        acc.total_reads += 1;
        if row.was_cold_miss {
            acc.cold_misses += 1;
        } else {
            acc.active_hits += 1;
        }
    }

    let skill_cold_miss_rate = if total_skill_reads == 0 {
        0.0
    } else {
        (skill_cold_misses as f64) / (total_skill_reads as f64)
    };
    let skill_thrashing_detected = skill_cold_misses >= 3 && skill_cold_miss_rate >= 0.35;

    let mut per_skill: Vec<WorkingSetSkillStat> = skill_stats
        .into_iter()
        .map(|(skill_name, acc)| WorkingSetSkillStat {
            currently_active: active_skill_set.contains(skill_name.as_str()),
            skill_name,
            total_reads: acc.total_reads,
            active_hits: acc.active_hits,
            cold_misses: acc.cold_misses,
        })
        .collect();
    per_skill.sort_by(|a, b| {
        b.total_reads
            .cmp(&a.total_reads)
            .then_with(|| a.skill_name.cmp(&b.skill_name))
    });

    let mut promote_skills: Vec<String> = per_skill
        .iter()
        .filter(|s| !s.currently_active && s.cold_misses >= min_hits)
        .map(|s| s.skill_name.clone())
        .collect();
    promote_skills.sort();

    let read_skills: BTreeSet<&str> = per_skill
        .iter()
        .filter(|s| s.total_reads > 0)
        .map(|s| s.skill_name.as_str())
        .collect();
    let evict_skills: Vec<String> = if total_skill_reads >= 5 {
        current_active_skills
            .iter()
            .filter(|s| !read_skills.contains(s.as_str()))
            .cloned()
            .collect()
    } else {
        Vec::new()
    };

    let evict_skill_set: BTreeSet<&str> = evict_skills.iter().map(String::as_str).collect();
    let mut recommended_skills: Vec<String> = current_active_skills
        .iter()
        .filter(|s| !evict_skill_set.contains(s.as_str()))
        .cloned()
        .collect();
    for s in &promote_skills {
        if !recommended_skills.iter().any(|x| x == s) {
            recommended_skills.push(s.clone());
        }
    }
    recommended_skills.sort();

    WorkingSetReport {
        window_days,
        min_promote_hits: min_hits,
        total_invocations,
        hotbar_hits,
        cold_misses,
        cold_miss_rate: (cold_miss_rate * 10_000.0).round() / 10_000.0,
        thrashing_detected,
        current_hotbar,
        promote_to_hotbar,
        evict_from_hotbar,
        recommended_hotbar,
        per_server,
        skills: SkillWorkingSetReport {
            total_reads: total_skill_reads,
            active_hits: skill_active_hits,
            cold_misses: skill_cold_misses,
            cold_miss_rate: (skill_cold_miss_rate * 10_000.0).round() / 10_000.0,
            thrashing_detected: skill_thrashing_detected,
            current_active_skills,
            promote_skills,
            evict_skills,
            recommended_skills,
            per_skill,
        },
    }
}

/// Zero-LLM deterministic auto-proposer: if Working-Set analysis finds thrashing or
/// actionable hotbar/skill promotions & evictions, queues a single deduplicated human-approval
/// Proposal into `state.db` (`agent_proposals`) ready for one-click approval in Web Console.
pub fn maybe_queue_working_set_proposal(
    db: &StateDb,
    report: &WorkingSetReport,
) -> Result<Option<String>> {
    if !report.has_recommendations() {
        return Ok(None);
    }

    let payload = serde_json::json!({
        "action": "optimize_working_set",
        "recommended_hotbar": report.recommended_hotbar,
        "promote_to_hotbar": report.promote_to_hotbar,
        "evict_from_hotbar": report.evict_from_hotbar,
        "promote_skills": report.skills.promote_skills,
        "evict_skills": report.skills.evict_skills,
        "recommended_skills": report.skills.recommended_skills,
    });
    let payload_json = serde_json::to_string(&payload)?;

    // Deduplicate against existing pending optimize_working_set proposals
    let pending = db.list_pending_proposals().unwrap_or_default();
    if pending
        .iter()
        .any(|p| p.action == "optimize_working_set" && p.payload_json == payload_json)
    {
        return Ok(None);
    }

    let mut parts = Vec::new();
    if !report.promote_to_hotbar.is_empty() {
        parts.push(format!("+MCP hotbar {:?}", report.promote_to_hotbar));
    }
    if !report.evict_from_hotbar.is_empty() {
        parts.push(format!("-MCP hotbar {:?}", report.evict_from_hotbar));
    }
    if !report.skills.promote_skills.is_empty() {
        parts.push(format!("+Skills {:?}", report.skills.promote_skills));
    }
    if !report.skills.evict_skills.is_empty() {
        parts.push(format!("-Skills {:?}", report.skills.evict_skills));
    }
    let summary = format!("Auto Working-Set optimization: {}", parts.join(" · "));

    let mcp_delta = (report.promote_to_hotbar.len() as i64 - report.evict_from_hotbar.len() as i64) * 350;
    let skill_delta = (report.skills.promote_skills.len() as i64 - report.skills.evict_skills.len() as i64) * 60;

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let prop_id = format!(
        "prop-ws-{:x}{:04x}",
        now.as_secs(),
        now.subsec_nanos() & 0xffff
    );

    db.insert_proposal(&AgentProposalRow {
        id: prop_id.clone(),
        agent: "working_set_miner".to_string(),
        action: "optimize_working_set".to_string(),
        target_id: "working_set".to_string(),
        summary: summary.clone(),
        delta_tokens: mcp_delta + skill_delta,
        payload_json,
        status: "pending".to_string(),
        created_at: format!("{}", now.as_secs()),
    })?;
    let _ = db.log_audit(
        "working_set_propose",
        "working_set_miner",
        "working_set",
        &format!("queued {}: {}", prop_id, summary),
        0.0,
        false,
    );
    Ok(Some(prop_id))
}
