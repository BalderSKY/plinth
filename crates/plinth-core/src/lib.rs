pub mod helpers;
pub mod manifest;
pub mod model;
pub mod state;
pub mod store;
pub mod working_set;
pub mod workspace;

pub use helpers::{
    atomic_write_bytes, ensure_mcp_in_active_profile, expand_home, set_skill_enabled_in_manifest,
    validate_blocking_manifest,
};
pub use manifest::{
    detect_plaintext_secret, extract_env_refs, resolve_env_refs, AgentApiMode, AgentApiSpec,
    AgentSpec, BudgetSpec, DriftConfig, DriftMode, EnvManifest, GatewaySpec, GuardrailsSpec,
    HookSpec, MarketSourceKind, MarketSourceSpec, McpServerSpec, McpTransport, ProfileSpec,
    RuleSpec, SkillsSpec, ValidationIssue, ValidationReport, WorkspaceRule,
};
pub use workspace::{
    discover_workspace_overlay, is_git_worktree, merge_workspace_overlay, WorkspaceOverlay,
};
pub use model::{
    ApplyReport, AuditFinding, AuditReport, ContextBudgetReport, DriftItem, HarnessBudget,
    HarnessStatus, PatchFormat, PlanAction, PlanItem, PlanReport, ProjectedTarget, ResourceClass,
    RollbackReport, Severity, StatusReport,
};
pub use state::{
    AgentProposalRow, AuditEvent, ManagedResourceRow, SessionLeaseRow, SkillTraceRow, SnapshotRow,
    StateDb, ToolTraceRow,
};
pub use store::{CasStore, StoreBlob};
pub use working_set::{
    analyze_full_working_set, analyze_working_set, maybe_queue_working_set_proposal,
    SkillWorkingSetReport, WorkingSetReport, WorkingSetServerStat, WorkingSetSkillStat,
};
