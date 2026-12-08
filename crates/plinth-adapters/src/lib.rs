pub mod adapter;
pub mod bundle;
pub mod doctor;
pub mod engine;
pub mod harnesses;
pub mod hooks;
pub mod magpie;
pub mod market;
pub mod mcp_health;
pub mod patcher;
pub mod skills;
pub mod workspace;

pub use adapter::{HarnessAdapter, HarnessMetadata, HarnessRegistry, HarnessTier};
pub use bundle::{
    export_portable_bundle, generate_lockfile, import_portable_bundle, render_codeowners,
    render_env_template, verify_lockfile, LockVerifyReport, PortableBundle, PlinthLockfile,
};
pub use doctor::{
    clean_stale_pid_file, is_pid_live_plinth, render_shell_hook, render_systemd_user_unit,
    run_doctor, CheckStatus, DaemonPidFile, DoctorCheck, DoctorReport,
};
pub use engine::{GcReport, ProjectionEngine, SalvageCandidate, SnapshotDiffEntry};
pub use harnesses::{compile_targets, import_local_manifest, run_audit};
pub use hooks::{
    detect_skill_read_from_hook, evaluate_hook_stdin, generate_pretooluse_snippet, lint_hooks,
    HookVerdict, HooksAuditReport,
};
pub use magpie::{inspect_magpie, MagpieReport};
pub use market::{
    apply_business_blueprint, assess_supply_chain, build_market_catalog,
    enforce_supply_chain_policy, execute_prepared_blueprint_apply,
    execute_prepared_market_install, install_market_item, parse_catalog_json,
    prepare_blueprint_apply, prepare_market_install, validate_market_source_spec,
    ApplyBlueprintReport, BusinessBlueprint, BusinessDomain, InstallMarketReport,
    MarketCatalogView, MarketItem, MarketItemKind, OwnershipState, PreparedBlueprintApply,
    PreparedMarketInstall, SourceStatus, WarehouseSummary,
};
pub use mcp_health::{check_mcp_health, resolve_executable, HealthStatus, McpHealthReport, McpServerHealth};
pub use patcher::{
    canonical_json_key_hash, canonical_json_value_hash, canonical_toml_table_hash,
    patch_json_top_key, patch_toml_table,
};
pub use skills::{
    evolve_vault_skill, read_vault_skill, scan_skills, search_vault_skills,
    sync_skill_vault_symlinks, SkillDuplicate, SkillEntry, SkillEvolveResult, SkillOverlap,
    SkillReadResult, SkillsReport, VaultSkillSummary,
};
pub use workspace::{
    bootstrap_workspace, export_claude_mcp_json, find_aoci_binary, inspect_pstack_global,
    inspect_workspace, list_and_discover_workspaces, project_workspace_files,
    run_workspace_aoci_action, slugify_workspace_id, sync_pstack_global, PstackGlobalStatus,
    WorkspaceAociActionReport, WorkspaceAociInfo, WorkspaceApplyReport, WorkspaceBootstrapOpts,
    WorkspaceBootstrapReport, WorkspaceDesiredGovernance, WorkspaceDocsInfo, WorkspaceGitInfo,
    WorkspaceHooksInfo, WorkspaceInspection, WorkspaceMattInfo, WorkspaceMcpInfo,
    WorkspaceOverlayInfo,
};
