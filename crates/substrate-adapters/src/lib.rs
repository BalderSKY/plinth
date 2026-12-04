pub mod bundle;
pub mod doctor;
pub mod engine;
pub mod harnesses;
pub mod hooks;
pub mod magpie;
pub mod mcp_health;
pub mod patcher;
pub mod skills;
pub mod workspace;

pub use bundle::{
    export_portable_bundle, generate_lockfile, import_portable_bundle, render_codeowners,
    render_env_template, verify_lockfile, LockVerifyReport, PortableBundle, SubstrateLockfile,
};
pub use doctor::{
    clean_stale_pid_file, is_pid_live_substrate, render_shell_hook, render_systemd_user_unit,
    run_doctor, CheckStatus, DaemonPidFile, DoctorCheck, DoctorReport,
};
pub use engine::{GcReport, ProjectionEngine, SalvageCandidate, SnapshotDiffEntry};
pub use harnesses::{compile_targets, import_local_manifest, run_audit};
pub use hooks::{evaluate_hook_stdin, generate_pretooluse_snippet, lint_hooks, HookVerdict, HooksAuditReport};
pub use magpie::{inspect_magpie, MagpieReport};
pub use mcp_health::{check_mcp_health, resolve_executable, HealthStatus, McpHealthReport, McpServerHealth};
pub use patcher::{
    canonical_json_key_hash, canonical_json_value_hash, canonical_toml_table_hash,
    patch_json_top_key, patch_toml_table,
};
pub use skills::{scan_skills, SkillDuplicate, SkillEntry, SkillOverlap, SkillsReport};
pub use workspace::{export_claude_mcp_json, project_workspace_files, WorkspaceApplyReport};
