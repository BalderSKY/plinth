# Plinth Backend API Specification (`/api/v1/*` & `/ws/events`)

> **Source of Truth**: `crates/plinth-server/src/lib.rs`, `crates/plinth-server/src/v1.rs`, `docs/api-v1.schema.json`, `web/src/api/types.ts`, `web/src/api/client.ts`.
> **Base URL**: `http://127.0.0.1:4242` (or auto-port `4243..4262`). Same-origin in production (`web/dist` embedded into binary via `rust-embed`).

---

## 0. Hard Rules for Any Frontend / External AI

1. **ONLY use the 17 `/api/v1/*` endpoints and `/ws/events` documented below.** Never call legacy `/api/*` paths.
2. **Do NOT invent endpoints or field names.** If a UI idea needs data not yet exposed (for example, a live pre-apply line-by-line file diff or local harness import endpoint), you MUST explicitly mark it as `[NEEDS NEW BACKEND ENDPOINT]` instead of silently assuming it exists.
3. **Every write endpoint returns `CommandResponse` containing a fresh `workbench: WorkbenchState`.** Replace local workbench state directly from `response.workbench` — do NOT trigger a redundant `GET /api/v1/workbench` after a successful command.
4. **Always send `expected_revision: workbench.revision`** on manifest-mutating requests. Handle `HTTP 409` (`code: "REVISION_CONFLICT"`) gracefully using `error.current_revision`.
5. **Auth header (optional local token)**: If `PLINTH_API_TOKEN` is set on the server, write endpoints require `Authorization: Bearer <token>` (or `X-Plinth-Token`). In default local mode (unset), no auth header is needed.

---

## 1. Complete Endpoint Inventory (17 REST + 1 WebSocket)

### Read Endpoints

| Method | Path | Query Params | Response Type | Purpose |
| :--- | :--- | :--- | :--- | :--- |
| `GET` | `/api/v1/workbench` | `probe=true` (run live MCP stdio/http probe)<br>`refresh=true` (refresh remote source cache) | `WorkbenchState` | Full UI hydration: revision, harnesses, equipment, sets/profiles, budget/weight, guard, gateway, leases, proposals, recent events |
| `GET` | `/api/v1/diagnostics` | *(none)* | `DiagnosticsState` | Snapshot/generation history (`generations[]`), `doctor` checks, `audit` findings, raw `manifest_toml` |
| `GET` | `/api/v1/generations/{id}/diff` | *(none)* | `GenerationDiffEntry[]` | Target-file SHA diff between snapshot `{id}` and current live disk state |

### Write / Command Endpoints (All return `CommandResponse`)

| Method | Path | Request Body Type | Notes |
| :--- | :--- | :--- | :--- |
| `POST` | `/api/v1/equipment/{id}` | `EquipmentCommandReq` | `action`: `"equip" \| "stash" \| "unseal" \| "toggle_hotbar"`. Optional `harnesses?: string[]` to update target hosts; optional `allow_unpinned?: boolean`. |
| `POST` | `/api/v1/sets/{id}/apply` | `SetApplyReq` | Activate a profile or blueprint set (`{ expected_revision? }`). |
| `POST` | `/api/v1/gateway` | `GatewayCommandReq` | Toggle gateway mode, update hotbar array, or `default_lease_ttl_secs`. |
| `POST` | `/api/v1/sources` | `SourceUpsertReq` | Add/update a market/warehouse source (`http_json`, `local_dir`, `git_repo`). |
| `DELETE` | `/api/v1/sources/{id}` | *(none)* | Remove a configured source. |
| `POST` | `/api/v1/generations/rollback` | `RollbackReq` | Roll back to `snapshot_id` (or latest if omitted); supports `dry_run: true`. |
| `POST` | `/api/v1/generations/gc` | `GcReq` | Prune old snapshots (`keep_snapshots`, `dry_run`). |
| `POST` | `/api/v1/apply` | `{}` | Force atomic projection of current `env.toml` to all configured harnesses (auto-creates Snapshot). |
| `PUT` | `/api/v1/manifest/toml` | `ManifestTomlReq` | Validate and save raw `env.toml` text (`{ toml, apply?, expected_revision? }`). |
| `POST` | `/api/v1/guard/{action}` | `GuardActionReq` | `{action}` MUST be `"pause"`, `"resume"`, or `"reset_breakers"`. `pause` accepts `{ duration_secs? }`. |
| `POST` | `/api/v1/proposals/{id}/approve` | `{}` | Approve a pending `propose_only` Agent proposal and apply it to `env.toml` + hosts. |
| `POST` | `/api/v1/proposals/{id}/reject` | `{}` | Reject a pending Agent proposal (non-destructive). |
| `POST` | `/api/v1/leases/{id}/promote` | `{}` | Promote a temporary `SessionLease` permanently into `env.toml` and delete the lease. |
| `DELETE` | `/api/v1/leases/{id}` | *(none)* | Immediately revoke an active `SessionLease`. |

### Real-Time WebSocket

| Protocol | Path | Frame Payload | Behavior |
| :--- | :--- | :--- | :--- |
| `WS` | `/ws/events` | JSON `AuditEvent` | Pushes real-time events (`apply`, `drift_healed`, `breakers_reset`, `agent_propose`, `agent_session_lease`, `manifest_changed`, etc.) within `< 20ms`–`200ms`. Frontend should append to live stream and debounce a `GET /api/v1/workbench` refresh on external mutations. |

---

## 2. Error Envelope & Special Flows

All non-2xx responses from `/api/v1/*` return structured JSON `ApiError`:

```json
{
  "ok": false,
  "code": "REVISION_CONFLICT",
  "message": "Manifest revision conflict: expected rev-stale000000, current rev-7b03107defa7",
  "retryable": true,
  "current_revision": "rev-7b03107defa7"
}
```

### Valid `ApiErrorCode` Values
- `REVISION_CONFLICT` (`HTTP 409`, `retryable: true`) — Stale `expected_revision`. UI MUST surface non-destructive refresh/merge using `current_revision`.
- `UNPINNED_CONFIRM_REQUIRED` (`HTTP 400`, `retryable: true`) — Equipping an unpinned package (e.g., `npx @latest`). UI MUST show explicit supply-chain confirmation dialog and retry with `allow_unpinned: true`.
- `LOCKED_EQUIPMENT` (`HTTP 403`, `retryable: false`) — Target MCP is protected (e.g., `plinth` itself cannot be stashed).
- `VALIDATION_FAILED` (`HTTP 400`, `retryable: false`) — Invalid `env.toml` syntax, secret leak, or schema rule failure.
- `NOT_FOUND` (`HTTP 404`), `BAD_REQUEST` (`HTTP 400`), `FORBIDDEN` (`HTTP 403`), `INTERNAL_ERROR` (`HTTP 500`).

---

## 3. Exact TypeScript Contract (`web/src/api/types.ts` 1:1)

> **Important naming note**: While the human-facing glossary in `CONTEXT.md` uses `Capability` / `Profile` / `Budget` / `Snapshot`, the **live wire JSON keys** on `/api/v1/*` currently use `equipment` / `sets` / `weight` / `generations`. **Frontend UI labels can use the glossary words, but network code MUST use these exact wire field names.**

```ts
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

export interface WorkbenchState {
  version: 1;
  revision: string;                 // e.g. "rev-7b03107defa7"
  active_set_id: string;            // e.g. "default"
  gateway: {
    enabled: boolean;
    hotbar: string[];
    default_lease_ttl_secs: number;
    binary_path: string | null;
  };
  agent_api: {
    enabled: boolean;
    mode: 'direct_apply' | 'propose_only';
    protected_mcps: string[];
  };
  guard: {
    running: boolean;
    paused: boolean;
    paused_until: string | null;
    mode: 'auto_heal' | 'alert_only';
    open_breakers: string[];        // tripped target file paths
    total_heals: number;
  };
  weight: {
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
  };
  chassis: Array<{
    id: string;
    name: string;
    detail: string;
    locked: boolean;
    active: boolean;
  }>;
  harnesses: Array<{
    harness: string;                // "claude" | "codex" | "antigravity" | "pi" | "omp"
    intact_count: number;
    managed_count: number;
    drifted_count: number;
    status: 'online' | 'drifted' | 'idle';
  }>;
  equipment: Array<{
    id: string;
    name: string;
    kind: EquipmentKind;
    domain: BusinessDomain;
    summary: string;
    ownership: EquipmentOwnership;
    source_id: string;
    source_name: string;
    weight: { tokens: number; tools: number };
    effects: StatusEffect[];
    seal_detail: string | null;
    supply_chain: { pinned: boolean; warning: string | null };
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
  }>;
  sets: Array<{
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
  }>;
  sources: Array<{
    id: string;
    name: string;
    kind: SourceKind;
    url: string;
    enabled: boolean;
    item_count: number;
    status: SourceStatusCode;
    last_error: string | null;
  }>;
  leases: Array<{
    id: string;
    equipment_id: string;
    agent: string;
    reason: string;
    pin_hotbar: boolean;
    created_at: string;
    expires_at: string;
    ttl_remaining_secs: number;
  }>;
  proposals: Array<{
    id: string;
    agent: string;
    action: string;
    target_id: string;
    summary: string;
    delta_tokens: number;
    status: 'pending' | 'approved' | 'rejected';
    created_at: string;
  }>;
  recent_events: AuditEvent[];
  latest_snapshot_id: string | null;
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

export interface CommandResponse {
  ok: boolean;
  command: string;
  message: string;
  snapshot_id: string | null;
  workbench: WorkbenchState;
}

export interface DiagnosticsState {
  generations: Array<{
    id: string;
    created_at: string;
    reason: string;
    manifest_hash: string;
    has_manifest_toml: boolean;
  }>;
  doctor: {
    healthy: boolean;
    checks: Array<{
      name: string;
      status: string;
      detail: string;
      fix_hint?: string | null;
    }>;
  };
  audit: {
    findings: Array<{
      severity: string;
      category: string;
      title: string;
      detail: string;
      path?: string | null;
    }>;
    total_startup_tokens?: number;
  };
  manifest_toml: string;
}

export interface GenerationDiffEntry {
  target_path: string;
  status: string;
  snapshot_sha: string | null;
  current_sha: string | null;
}
```

### Request Payloads

```ts
export interface EquipmentCommandReq {
  action: 'equip' | 'stash' | 'unseal' | 'toggle_hotbar';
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
  kind: 'http_json' | 'local_dir' | 'git_repo';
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
```

---

## 4. Known Gaps (Where Frontend Must NOT Assume an Endpoint Exists Yet)

If the redesigned UI needs any of the following, keep them clearly marked as **Phase-2 Backend Additions** (or simulate gracefully in HTML prototypes only):
1. **Pre-Apply Line-Level Unified Diff (`GET /api/v1/plan`)**: Currently `GET /api/v1/generations/{id}/diff` returns file-level SHA status (`target_path`, `status`, `snapshot_sha`, `current_sha`), NOT line-by-line unified diff hunks.
2. **One-Click Local Import from Web UI (`POST /api/v1/import-local`)**: Currently `plinth init --import-local` exists in the CLI only, not yet exposed as a `/api/v1/*` HTTP route.
3. **Batch Equipment Mutation (`POST /api/v1/equipment/batch`)**: Currently bulk actions on the frontend call `POST /api/v1/equipment/{id}` sequentially, updating `expected_revision` from each returned `CommandResponse.workbench.revision`.
