pub mod manifest;
pub mod model;
pub mod state;
pub mod store;
pub mod workspace;

pub use manifest::{
    detect_plaintext_secret, extract_env_refs, resolve_env_refs, DriftConfig, DriftMode,
    EnvManifest, GuardrailsSpec, HookSpec, McpServerSpec, McpTransport, ProfileSpec, RuleSpec,
    SkillsSpec, ValidationIssue, ValidationReport, WorkspaceRule,
};
pub use workspace::{
    discover_workspace_overlay, is_git_worktree, merge_workspace_overlay, WorkspaceOverlay,
};
pub use model::{
    ApplyReport, AuditFinding, AuditReport, ContextBudgetReport, DriftItem, HarnessBudget,
    HarnessStatus, PatchFormat, PlanAction, PlanItem, PlanReport, ProjectedTarget, ResourceClass,
    RollbackReport, Severity, StatusReport,
};
pub use state::{AuditEvent, ManagedResourceRow, SnapshotRow, StateDb};
pub use store::{CasStore, StoreBlob};
