use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ResourceClass {
    /// Whole-file immutable symlink into 0555 CAS store (0444 blob)
    ClassA,
    /// Shared/mixed file: writable on disk, field-level surgical patch + canonical subtree hash
    ClassB,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", content = "key", rename_all = "snake_case")]
pub enum PatchFormat {
    RawBytes,
    JsonTopKey(String),
    TomlTable(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectedTarget {
    pub harness: String,
    pub target_path: PathBuf,
    pub class: ResourceClass,
    pub format: PatchFormat,
    /// For ClassA: full file bytes. For ClassB: canonical JSON representation of owned subtree.
    pub desired_payload: String,
    /// File extension for CAS store blob (ClassA only)
    pub ext: String,
    /// Canonical SHA-256 of either full file (ClassA) or owned subtree (ClassB)
    pub canonical_hash: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PlanAction {
    NoOp,
    Create,
    Update,
    Relink,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanItem {
    pub harness: String,
    pub target_path: PathBuf,
    pub class: ResourceClass,
    pub action: PlanAction,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_preview: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanReport {
    pub profile: String,
    pub items: Vec<PlanItem>,
    pub changes_needed: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApplyReport {
    pub snapshot_id: Option<String>,
    pub applied_count: usize,
    pub noop_count: usize,
    pub items: Vec<PlanItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RollbackReport {
    pub snapshot_id: String,
    pub restored_files: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriftItem {
    pub harness: String,
    pub target_path: PathBuf,
    pub class: ResourceClass,
    pub expected_hash: String,
    pub actual_hash: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HarnessStatus {
    pub harness: String,
    pub managed_count: usize,
    pub intact_count: usize,
    pub drifted_count: usize,
    pub targets: Vec<TargetLiveState>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TargetLiveState {
    pub target_path: PathBuf,
    pub class: ResourceClass,
    pub intact: bool,
    pub detail: String,
    pub expected_hash: String,
    pub actual_hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusReport {
    pub active_profile: String,
    pub harnesses: Vec<HarnessStatus>,
    pub total_managed: usize,
    pub total_drifted: usize,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditFinding {
    pub severity: Severity,
    pub category: String,
    pub harness: String,
    pub path: Option<PathBuf>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HarnessBudget {
    pub harness: String,
    pub mcp_count: usize,
    pub rules_bytes: usize,
    pub skills_count: usize,
    pub estimated_tokens: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextBudgetReport {
    pub per_harness: Vec<HarnessBudget>,
    pub total_skills_installed: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditReport {
    pub findings: Vec<AuditFinding>,
    pub budget: ContextBudgetReport,
}
