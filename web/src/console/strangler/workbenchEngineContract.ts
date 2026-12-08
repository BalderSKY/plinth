/**
 * Strangler Fig Contract Boundary: Console Workbench Engine
 *
 * Defines the minimal external contract extracted from web/src/console/runtime.js.
 * Sub-structures are strictly typed to match `docs/api-v1.schema.json` and live
 * `/api/v1/workbench` payloads so clean-room implementations never guess field names.
 */

export type EquipmentKind = 'mcp' | 'skill' | string;
export type OwnershipState = 'equipped' | 'leased' | 'stashed' | 'remote' | string;
export type BudgetTier = 'light' | 'medium' | 'overloaded';

export interface EquipmentWeight {
  tokens: number;
  tools: number;
}

export interface EquipmentSupplyChain {
  pinned: boolean;
  warning: string | null;
}

export interface EquipmentRecord {
  id: string;
  name: string;
  kind: EquipmentKind;
  domain?: string;
  summary: string;
  ownership: OwnershipState;
  source_id?: string;
  source_name?: string;
  hotbar: boolean;
  locked?: boolean;
  harnesses: string[];
  effects: string[];
  seal_detail?: string | null;
  supply_chain?: EquipmentSupplyChain;
  transport?: string | null;
  endpoint?: string | null;
  args?: string[];
  env_vars?: string[];
  health_status?: string;
  issues?: string[];
  tags?: string[];
  path?: string | null;
  weight: EquipmentWeight;
  [key: string]: unknown;
}

export interface WorkbenchWeight {
  used_tokens: number;
  max_tokens: number;
  pct: number;
  tier: BudgetTier;
  equipped_mcps: number;
  stashed_mcps: number;
  equipped_skills: number;
  stashed_skills: number;
  estimated_tools: number;
  max_tools_warn: number;
}

export interface WorkbenchGateway {
  enabled: boolean;
  default_lease_ttl_secs: number;
  hotbar: string[];
  [key: string]: unknown;
}

export interface WorkbenchAgentApi {
  enabled?: boolean;
  mode: string;
  protected_mcps: string[];
  [key: string]: unknown;
}

export interface WorkbenchGuard {
  running?: boolean;
  paused: boolean;
  mode?: string;
  open_breakers: string[];
  total_heals: number;
}

export interface WorkbenchHarness {
  harness: string;
  intact_count?: number;
  managed_count?: number;
  drifted_count?: number;
  status: string;
}

export interface WorkbenchChassisItem {
  id: string;
  name: string;
  detail: string;
  locked?: boolean;
}

export interface WorkbenchSource {
  id: string;
  name: string;
  kind: string;
  url: string;
  enabled?: boolean;
  item_count?: number;
  status?: string;
}

export interface WorkbenchLease {
  id: string;
  equipment_id: string;
  agent: string;
  reason?: string;
  ttl_remaining_secs: number;
}

export interface WorkbenchProposal {
  id: string;
  agent: string;
  action?: string;
  target_id: string;
  summary: string;
  delta_tokens: number;
  status?: string;
}

export interface WorkbenchSet {
  id: string;
  name?: string;
  label?: string;
  summary?: string;
  desc?: string;
  active?: boolean;
  est_tokens: number;
  delta_tokens?: number;
  mcps?: string[];
  skills?: string[];
  [key: string]: unknown;
}

export interface WorkbenchEvent {
  id?: number;
  ts?: string;
  event_type?: string;
  harness?: string;
  target_path?: string;
  detail?: string;
  latency_ms?: number;
  healed?: boolean;
  [key: string]: unknown;
}

export interface WorkbenchPayload {
  version?: number;
  revision: string;
  active_set_id: string;
  latest_snapshot_id?: string | null;
  equipment: EquipmentRecord[];
  weight: WorkbenchWeight;
  gateway: WorkbenchGateway;
  agent_api: WorkbenchAgentApi;
  guard?: WorkbenchGuard;
  harnesses?: WorkbenchHarness[];
  chassis?: WorkbenchChassisItem[];
  sources?: WorkbenchSource[];
  leases?: WorkbenchLease[];
  proposals?: WorkbenchProposal[];
  sets: WorkbenchSet[];
  recent_events?: WorkbenchEvent[];
  [key: string]: unknown;
}

export interface EquipmentFilterCriteria {
  selectedHarness: string;
  selectedDomain: string;
  quickFilter: string;
  searchQuery: string;
}

export interface WorkbenchEngine {
  /**
   * Returns a deep-cloned and normalized copy of a raw live API workbench payload.
   * Must not mutate the input `raw` object.
   */
  normalizeLiveWorkbench(raw: WorkbenchPayload): WorkbenchPayload;

  /**
   * Recomputes derived budget weight, gateway hotbar IDs, and set active/delta_tokens
   * in place on `wb`.
   */
  recomputeWorkbenchDerived(wb: WorkbenchPayload): void;

  /**
   * Renders the declarative `~/.plinth/env.toml` preview string from `wb`.
   */
  generateManifestToml(wb: WorkbenchPayload): string;

  /**
   * Filters equipment items according to harness, domain, quick filter, and search query.
   * Must not mutate the input `equipment` array.
   */
  filterEquipment(
    equipment: EquipmentRecord[],
    criteria: EquipmentFilterCriteria
  ): EquipmentRecord[];
}
