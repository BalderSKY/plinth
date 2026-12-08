/**
 * Plinth Workbench API v1 Contract
 * Mirrors docs/api-v1.schema.json and crates/plinth-server/src/v1.rs 1:1.
 * No normalization patches allowed: backend guarantees these exact shapes.
 */

export type BusinessDomain = 'engineering' | 'research' | 'design' | 'security' | 'ops';
export type EquipmentKind = 'mcp' | 'skill';
export type EquipmentOwnership = 'remote' | 'stashed' | 'equipped' | 'leased';
export type WeightTier = 'light' | 'medium' | 'overloaded';
export type StatusEffect =
  | 'sealed'
  | 'corrupted'
  | 'drifted'
  | 'locked'
  | 'missing_binary'
  | 'missing_env'
  | 'unpinned'
  | 'warning';
export type SourceKind = 'builtin' | 'http_json' | 'local_dir' | 'git_repo';
export type SourceStatusCode = 'builtin' | 'online' | 'cached' | 'local' | 'error';
export type HealthStatusCode = 'healthy' | 'degraded' | 'unhealthy' | 'disabled' | 'unprobed';

export interface GatewayConfig {
  enabled: boolean;
  hotbar: string[];
  default_lease_ttl_secs: number;
  binary_path: string | null;
}

export interface AgentApiPolicy {
  enabled: boolean;
  mode: 'direct_apply' | 'propose_only';
  protected_mcps: string[];
}

export interface GuardSummary {
  running: boolean;
  paused: boolean;
  paused_until: string | null;
  mode: 'auto_heal' | 'alert_only';
  open_breakers: string[];
  total_heals: number;
}

export interface WeightSummary {
  used_tokens: number;
  max_tokens: number;
  pct: number;
  tier: WeightTier;
  equipped_mcps: number;
  stashed_mcps: number;
  equipped_skills: number;
  stashed_skills: number;
  estimated_tools: number;
  max_tools_warn: number;
}

export interface ChassisModule {
  id: string;
  name: string;
  detail: string;
  locked: boolean;
  active: boolean;
}

export interface HarnessSlot {
  harness: string;
  intact_count: number;
  managed_count: number;
  drifted_count: number;
  status: 'online' | 'drifted' | 'idle';
}

export interface Equipment {
  id: string;
  name: string;
  kind: EquipmentKind;
  domain: BusinessDomain;
  summary: string;
  ownership: EquipmentOwnership;
  source_id: string;
  source_name: string;
  weight: {
    tokens: number;
    tools: number;
  };
  effects: StatusEffect[];
  seal_detail: string | null;
  supply_chain: {
    pinned: boolean;
    warning: string | null;
  };
  hotbar: boolean;
  locked: boolean;
  transport: 'stdio' | 'http' | 'sse' | null;
  endpoint: string | null;
  args: string[];
  env_vars: string[];
  harnesses: string[];
  health_status: HealthStatusCode;
  issues: string[];
  tags: string[];
  path: string | null;
}

export interface LoadoutSet {
  id: string;
  name: string;
  origin: 'profile' | 'blueprint';
  domain: BusinessDomain | null;
  summary: string;
  active: boolean;
  mcps: string[];
  skills: string[];
  est_tokens: number;
  delta_tokens: number;
  match_pct: number;
}

export interface SourceEntry {
  id: string;
  name: string;
  kind: SourceKind;
  url: string;
  enabled: boolean;
  item_count: number;
  status: SourceStatusCode;
  last_error: string | null;
}

export interface AuditEvent {
  id: number;
  ts: string;
  event_type: string;
  harness: string;
  target_path: string;
  detail: string;
  latency_ms: number;
  healed: boolean;
}

export type ApiErrorCode =
  | 'REVISION_CONFLICT'
  | 'UNPINNED_CONFIRM_REQUIRED'
  | 'LOCKED_EQUIPMENT'
  | 'VALIDATION_FAILED'
  | 'NOT_FOUND'
  | 'BAD_REQUEST'
  | 'FORBIDDEN'
  | 'INTERNAL_ERROR';

export interface ApiError {
  ok: false;
  code: ApiErrorCode;
  message: string;
  error?: string;
  retryable: boolean;
  current_revision?: string | null;
}

export interface LeaseEntry {
  id: string;
  equipment_id: string;
  agent: string;
  reason: string;
  pin_hotbar: boolean;
  created_at: string;
  expires_at: string;
  ttl_remaining_secs: number;
}

export type ProposalStatus = 'pending' | 'approved' | 'rejected';

export interface ProposalEntry {
  id: string;
  agent: string;
  action: string;
  target_id: string;
  summary: string;
  delta_tokens: number;
  status: ProposalStatus;
  created_at: string;
}

export interface WorkbenchState {
  version: 1;
  revision: string;
  active_set_id: string;
  gateway: GatewayConfig;
  agent_api: AgentApiPolicy;
  guard: GuardSummary;
  weight: WeightSummary;
  chassis: ChassisModule[];
  harnesses: HarnessSlot[];
  equipment: Equipment[];
  sets: LoadoutSet[];
  sources: SourceEntry[];
  leases: LeaseEntry[];
  proposals: ProposalEntry[];
  recent_events: AuditEvent[];
  latest_snapshot_id: string | null;
}

export interface GenerationSummary {
  id: string;
  created_at: string;
  reason: string;
  manifest_hash: string;
  has_manifest_toml: boolean;
}

export interface GenerationDiffEntry {
  target_path: string;
  status: string;
  snapshot_sha: string | null;
  current_sha: string | null;
}

export interface DoctorCheck {
  name: string;
  status: string;
  detail: string;
  fix_hint?: string | null;
}

export interface DoctorReport {
  healthy: boolean;
  checks: DoctorCheck[];
}

export interface AuditFinding {
  severity: string;
  category: string;
  title: string;
  detail: string;
  path?: string | null;
}

export interface AuditReport {
  findings: AuditFinding[];
  total_startup_tokens?: number;
}

export interface DiagnosticsState {
  generations: GenerationSummary[];
  doctor: DoctorReport;
  audit: AuditReport;
  manifest_toml: string;
}

export interface CommandResponse {
  ok: boolean;
  command: string;
  message: string;
  snapshot_id: string | null;
  workbench: WorkbenchState;
}

export type EquipmentAction = 'equip' | 'stash' | 'unseal' | 'toggle_hotbar';

export interface EquipmentCommandReq {
  action: EquipmentAction;
  allow_unpinned?: boolean;
  harnesses?: string[] | null;
  expected_revision?: string | null;
}

export interface SetApplyReq {
  expected_revision?: string | null;
}

export interface GatewayCommandReq {
  enabled?: boolean | null;
  hotbar?: string[] | null;
  default_lease_ttl_secs?: number | null;
  expected_revision?: string | null;
}

export interface SourceUpsertReq {
  id: string;
  name: string;
  kind: Exclude<SourceKind, 'builtin'>;
  url: string;
  enabled?: boolean;
  description?: string | null;
  expected_revision?: string | null;
}

export interface RollbackReq {
  snapshot_id?: string | null;
  dry_run?: boolean;
  expected_revision?: string | null;
}

export interface GcReq {
  keep_snapshots?: number;
  dry_run?: boolean;
}

export interface ManifestTomlReq {
  toml: string;
  apply?: boolean;
  expected_revision?: string | null;
}

export interface GuardActionReq {
  duration_secs?: number | null;
}

export interface DocSection {
  level: number;
  title: string;
  bytes: number;
  est_tokens: number;
  body: string;
}

export interface CompanionFileEntry {
  rel_path: string;
  bytes: number;
  est_tokens: number;
}

export interface EquipmentDocResponse {
  id: string;
  kind: string;
  doc_type: string;
  source_path: string | null;
  frontmatter_raw: string | null;
  frontmatter_bytes: number;
  frontmatter_tokens: number;
  body_bytes: number;
  body_tokens: number;
  raw_markdown: string;
  sections: DocSection[];
  companion_files: CompanionFileEntry[];
  active_file: string | null;
}

export interface WorkspaceGitInfo {
  is_git_repo: boolean;
  is_worktree: boolean;
  branch: string | null;
  dirty_count: number;
  remote_url?: string | null;
  remote_repo?: string | null;
}

export interface WorkspaceMattInfo {
  configured: boolean;
  detected_tracker: 'github' | 'gitlab' | 'local' | string;
  is_monorepo: boolean;
  issue_tracker_md: boolean;
  triage_labels_md: boolean;
  domain_md: boolean;
  adr_dir: boolean;
  has_agent_skills_block: boolean;
  has_verify_skill: boolean;
}

export interface PstackGlobalStatus {
  agents_file: boolean;
  claude_file: boolean;
  cursor_file: boolean;
  synced: boolean;
  budget: string | null;
}

export interface WorkspaceAociInfo {
  binary_available: boolean;
  initialized: boolean;
  state: 'uninitialized' | 'skeleton' | 'aligned' | 'drift' | 'unavailable' | string;
  indexed_entries: number;
  baseline_files: number;
  missing_entries: number;
  detail: string;
}

export interface WorkspaceDocsInfo {
  agents_md: boolean;
  claude_md: boolean;
  context_md: boolean;
  coding_standards_md: boolean;
  agents_has_aoci_block: boolean;
}

export interface WorkspaceMcpInfo {
  has_mcp_json: boolean;
  has_codex_toml: boolean;
  servers: string[];
}

export interface WorkspaceHooksInfo {
  has_pre_commit: boolean;
  hooks_path_active: boolean;
  configured_hooks_path: string | null;
}

export interface WorkspaceOverlayInfo {
  has_plinth_toml: boolean;
  path: string | null;
}

export interface WorkspaceDesiredGovernance {
  aoci: boolean;
  hooks: boolean;
  project_mcp: boolean;
  docs_scaffold: boolean;
}

export interface WorkspaceInspection {
  id: string;
  name: string;
  path: string;
  exists: boolean;
  registered: boolean;
  profile: string;
  git: WorkspaceGitInfo;
  matt?: WorkspaceMattInfo;
  aoci: WorkspaceAociInfo;
  docs: WorkspaceDocsInfo;
  project_mcp: WorkspaceMcpInfo;
  hooks: WorkspaceHooksInfo;
  overlay: WorkspaceOverlayInfo;
  desired: WorkspaceDesiredGovernance;
  health: 'healthy' | 'partial' | 'uninitialized' | string;
  missing_items: string[];
}

export interface WorkspacesStateResponse {
  workspaces: WorkspaceInspection[];
  available_profiles: string[];
  aoci_binary: string | null;
  pstack_global?: PstackGlobalStatus;
}

export interface WorkspaceUpsertReq {
  id?: string | null;
  path: string;
  name?: string | null;
  profile?: string | null;
  aoci?: boolean;
  hooks?: boolean;
  project_mcp?: boolean;
  docs_scaffold?: boolean;
}

export interface WorkspaceBootstrapReq {
  path?: string | null;
  docs_scaffold?: boolean;
  hooks?: boolean;
  project_mcp?: boolean;
  aoci?: boolean;
  matt_skills?: boolean;
  matt_tracker?: 'auto' | 'github' | 'gitlab' | 'local' | string;
  matt_include_triage?: boolean;
}

export interface WorkspaceAociReq {
  action: 'init_scan' | 'scan' | 'verify';
  path?: string | null;
}

export interface WorkspaceMutationResponse {
  ok: boolean;
  workspace_id?: string;
  snapshot_id?: string | null;
  report?: Record<string, unknown>;
  state: WorkspacesStateResponse;
}

export interface CustomSlashCommandInfo {
  name: string;
  description: string;
  path: string;
}

export interface LaunchpadStatusResponse {
  ls_connected: boolean;
  ls_address: string | null;
  agy_binary: string | null;
  custom_commands: CustomSlashCommandInfo[];
}

export interface LaunchpadDispatchReq {
  title?: string | null;
  prompt: string;
  repo_path?: string | null;
  model?: string | null;
  effort?: string | null;
  mode?: string | null;
}

export interface LaunchpadDispatchResponse {
  ok: boolean;
  launched: boolean;
  conversation_id: string | null;
  cli_command: string;
  message: string;
}

export interface LaunchpadDraftState {
  repoId: string;
  templateId: string;
  idea: string;
  constraints: string[];
  effort: string;
  mode: string;
  model: string;
  lastCliCmd: string;
  lastLaunchedId: string | null;
  lastMessage: string;
  dispatching: boolean;
}
