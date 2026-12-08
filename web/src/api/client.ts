import type {
  ApiErrorCode,
  AuditEvent,
  CommandResponse,
  DiagnosticsState,
  EquipmentCommandReq,
  EquipmentDocResponse,
  GatewayCommandReq,
  GcReq,
  GenerationDiffEntry,
  GuardActionReq,
  ManifestTomlReq,
  RollbackReq,
  SetApplyReq,
  SourceUpsertReq,
  WorkbenchState,
  WorkspaceAociReq,
  WorkspaceBootstrapReq,
  WorkspaceMutationResponse,
  WorkspacesStateResponse,
  WorkspaceUpsertReq,
  LaunchpadStatusResponse,
  LaunchpadDispatchReq,
  LaunchpadDispatchResponse,
} from './types';

export class PlinthApiError extends Error {
  readonly status: number;
  readonly code: ApiErrorCode;
  readonly retryable: boolean;
  readonly currentRevision: string | null;

  constructor(
    message: string,
    opts: {
      status: number;
      code?: ApiErrorCode;
      retryable?: boolean;
      currentRevision?: string | null;
    }
  ) {
    super(message);
    this.name = 'PlinthApiError';
    this.status = opts.status;
    this.code = opts.code ?? (opts.status === 409 ? 'REVISION_CONFLICT' : 'INTERNAL_ERROR');
    this.retryable = opts.retryable ?? opts.status === 409;
    this.currentRevision = opts.currentRevision ?? null;
  }
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function isWorkbenchState(value: unknown): value is WorkbenchState {
  if (!isRecord(value)) return false;
  return (
    value.version === 1 &&
    typeof value.revision === 'string' &&
    typeof value.active_set_id === 'string' &&
    isRecord(value.gateway) &&
    isRecord(value.agent_api) &&
    isRecord(value.guard) &&
    isRecord(value.weight) &&
    Array.isArray(value.chassis) &&
    Array.isArray(value.harnesses) &&
    Array.isArray(value.equipment) &&
    Array.isArray(value.sets) &&
    Array.isArray(value.sources) &&
    Array.isArray(value.leases) &&
    Array.isArray(value.proposals) &&
    Array.isArray(value.recent_events)
  );
}

function isCommandResponse(value: unknown): value is CommandResponse {
  if (!isRecord(value)) return false;
  return (
    typeof value.ok === 'boolean' &&
    typeof value.command === 'string' &&
    typeof value.message === 'string' &&
    isWorkbenchState(value.workbench)
  );
}

function isDiagnosticsState(value: unknown): value is DiagnosticsState {
  if (!isRecord(value)) return false;
  return (
    Array.isArray(value.generations) &&
    isRecord(value.doctor) &&
    Array.isArray(value.doctor.checks) &&
    isRecord(value.audit) &&
    Array.isArray(value.audit.findings) &&
    typeof value.manifest_toml === 'string'
  );
}

function isGenerationDiffList(value: unknown): value is GenerationDiffEntry[] {
  return (
    Array.isArray(value) &&
    value.every(
      (entry) =>
        isRecord(entry) &&
        typeof entry.target_path === 'string' &&
        typeof entry.status === 'string'
    )
  );
}

function isAuditEvent(value: unknown): value is AuditEvent {
  if (!isRecord(value)) return false;
  return (
    typeof value.event_type === 'string' &&
    typeof value.harness === 'string' &&
    typeof value.target_path === 'string'
  );
}

function parseApiError(raw: string, status: number): PlinthApiError {
  if (!raw) {
    return new PlinthApiError(`HTTP ${status}`, { status });
  }
  try {
    const parsed: unknown = JSON.parse(raw);
    if (isRecord(parsed)) {
      const msg =
        (Array.isArray(parsed.errors) && parsed.errors.length > 0
          ? parsed.errors.map(String).join('; ')
          : null) ??
        (typeof parsed.message === 'string' && parsed.message ? parsed.message : null) ??
        (typeof parsed.error === 'string' && parsed.error ? parsed.error : null) ??
        `HTTP ${status}`;
      return new PlinthApiError(msg, {
        status,
        code: typeof parsed.code === 'string' ? (parsed.code as ApiErrorCode) : undefined,
        retryable: typeof parsed.retryable === 'boolean' ? parsed.retryable : undefined,
        currentRevision:
          typeof parsed.current_revision === 'string' ? parsed.current_revision : null,
      });
    }
  } catch {
    // Plain-text error response
  }
  return new PlinthApiError(raw, { status });
}

async function requestJson<T>(
  path: string,
  guard: (value: unknown) => value is T,
  init: RequestInit = {}
): Promise<T> {
  const res = await fetch(path, {
    ...init,
    headers: {
      'Content-Type': 'application/json',
      ...(init.headers ?? {}),
    },
  });

  if (!res.ok) {
    const raw = await res.text();
    throw parseApiError(raw, res.status);
  }

  const data: unknown = await res.json();
  if (!guard(data)) {
    throw new Error(`Unexpected response payload from ${path}`);
  }
  return data;
}

function postCommand(path: string, body?: unknown): Promise<CommandResponse> {
  return requestJson(path, isCommandResponse, {
    method: 'POST',
    body: body === undefined ? '{}' : JSON.stringify(body),
  });
}

export function fetchWorkbench(opts?: {
  probe?: boolean;
  refresh?: boolean;
}): Promise<WorkbenchState> {
  const params = new URLSearchParams();
  if (opts?.probe) params.set('probe', 'true');
  if (opts?.refresh) params.set('refresh', 'true');
  const query = params.toString();
  const path = query ? `/api/v1/workbench?${query}` : '/api/v1/workbench';
  return requestJson(path, isWorkbenchState);
}

export function fetchDiagnostics(): Promise<DiagnosticsState> {
  return requestJson('/api/v1/diagnostics', isDiagnosticsState);
}

function isEquipmentDocResponse(value: unknown): value is EquipmentDocResponse {
  if (!isRecord(value)) return false;
  return (
    typeof value.id === 'string' &&
    typeof value.doc_type === 'string' &&
    typeof value.raw_markdown === 'string' &&
    Array.isArray(value.sections) &&
    Array.isArray(value.companion_files)
  );
}

export function fetchEquipmentDoc(
  id: string,
  file?: string | null
): Promise<EquipmentDocResponse> {
  const query = file ? `?file=${encodeURIComponent(file)}` : '';
  return requestJson(
    `/api/v1/equipment/${encodeURIComponent(id)}/doc${query}`,
    isEquipmentDocResponse
  );
}

export function fetchGenerationDiff(id: string): Promise<GenerationDiffEntry[]> {
  return requestJson(
    `/api/v1/generations/${encodeURIComponent(id)}/diff`,
    isGenerationDiffList
  );
}

export function runEquipmentCommand(
  id: string,
  body: EquipmentCommandReq
): Promise<CommandResponse> {
  return postCommand(`/api/v1/equipment/${encodeURIComponent(id)}`, body);
}

export function applyLoadoutSet(
  id: string,
  body?: SetApplyReq
): Promise<CommandResponse> {
  return postCommand(`/api/v1/sets/${encodeURIComponent(id)}/apply`, body ?? {});
}

export function approveProposal(id: string): Promise<CommandResponse> {
  return postCommand(`/api/v1/proposals/${encodeURIComponent(id)}/approve`);
}

export function rejectProposal(id: string): Promise<CommandResponse> {
  return postCommand(`/api/v1/proposals/${encodeURIComponent(id)}/reject`);
}

export function revokeLease(id: string): Promise<CommandResponse> {
  return requestJson(`/api/v1/leases/${encodeURIComponent(id)}`, isCommandResponse, {
    method: 'DELETE',
  });
}

export function promoteLease(id: string): Promise<CommandResponse> {
  return postCommand(`/api/v1/leases/${encodeURIComponent(id)}/promote`);
}

export function updateGateway(body: GatewayCommandReq): Promise<CommandResponse> {
  return postCommand('/api/v1/gateway', body);
}

export function upsertSource(body: SourceUpsertReq): Promise<CommandResponse> {
  return postCommand('/api/v1/sources', body);
}

export function deleteSource(id: string): Promise<CommandResponse> {
  return requestJson(`/api/v1/sources/${encodeURIComponent(id)}`, isCommandResponse, {
    method: 'DELETE',
  });
}

export function rollbackGeneration(body: RollbackReq): Promise<CommandResponse> {
  return postCommand('/api/v1/generations/rollback', body);
}

export function gcGenerations(body: GcReq): Promise<CommandResponse> {
  return postCommand('/api/v1/generations/gc', body);
}

export function applyWorkbench(): Promise<CommandResponse> {
  return postCommand('/api/v1/apply');
}

export function saveManifestToml(body: ManifestTomlReq): Promise<CommandResponse> {
  return requestJson('/api/v1/manifest/toml', isCommandResponse, {
    method: 'PUT',
    body: JSON.stringify(body),
  });
}

export function runGuardAction(
  action: 'pause' | 'resume' | 'reset_breakers',
  body?: GuardActionReq
): Promise<CommandResponse> {
  return postCommand(`/api/v1/guard/${action}`, body);
}

function isWorkspacesStateResponse(value: unknown): value is WorkspacesStateResponse {
  if (!isRecord(value)) return false;
  return Array.isArray(value.workspaces) && Array.isArray(value.available_profiles);
}

function isWorkspaceMutationResponse(value: unknown): value is WorkspaceMutationResponse {
  if (!isRecord(value)) return false;
  return typeof value.ok === 'boolean' && isWorkspacesStateResponse(value.state);
}

export function fetchWorkspaces(): Promise<WorkspacesStateResponse> {
  return requestJson('/api/v1/workspaces', isWorkspacesStateResponse);
}

export function upsertWorkspace(body: WorkspaceUpsertReq): Promise<WorkspaceMutationResponse> {
  return requestJson('/api/v1/workspaces', isWorkspaceMutationResponse, {
    method: 'POST',
    body: JSON.stringify(body),
  });
}

export function deleteWorkspace(id: string): Promise<WorkspaceMutationResponse> {
  return requestJson(`/api/v1/workspaces/${encodeURIComponent(id)}`, isWorkspaceMutationResponse, {
    method: 'DELETE',
  });
}

export function bootstrapWorkspace(
  id: string,
  body: WorkspaceBootstrapReq
): Promise<WorkspaceMutationResponse> {
  return requestJson(
    `/api/v1/workspaces/${encodeURIComponent(id)}/bootstrap`,
    isWorkspaceMutationResponse,
    {
      method: 'POST',
      body: JSON.stringify(body),
    }
  );
}

export function runWorkspaceAoci(
  id: string,
  body: WorkspaceAociReq
): Promise<WorkspaceMutationResponse> {
  return requestJson(
    `/api/v1/workspaces/${encodeURIComponent(id)}/aoci`,
    isWorkspaceMutationResponse,
    {
      method: 'POST',
      body: JSON.stringify(body),
    }
  );
}

export function syncPstackGlobal(): Promise<WorkspaceMutationResponse> {
  return requestJson('/api/v1/workspaces/pstack-sync', isWorkspaceMutationResponse, {
    method: 'POST',
    body: '{}',
  });
}

function isLaunchpadStatusResponse(value: unknown): value is LaunchpadStatusResponse {
  return (
    isRecord(value) &&
    typeof value.ls_connected === 'boolean' &&
    Array.isArray(value.custom_commands)
  );
}

function isLaunchpadDispatchResponse(value: unknown): value is LaunchpadDispatchResponse {
  return (
    isRecord(value) &&
    typeof value.ok === 'boolean' &&
    typeof value.launched === 'boolean' &&
    typeof value.cli_command === 'string'
  );
}

export function fetchLaunchpadStatus(): Promise<LaunchpadStatusResponse> {
  return requestJson('/api/v1/launchpad/status', isLaunchpadStatusResponse);
}

export function dispatchLaunchpad(body: LaunchpadDispatchReq): Promise<LaunchpadDispatchResponse> {
  return requestJson('/api/v1/launchpad/dispatch', isLaunchpadDispatchResponse, {
    method: 'POST',
    body: JSON.stringify(body),
  });
}

export function subscribeEvents(
  onEvent: (ev: AuditEvent) => void,
  onStatus: (connected: boolean) => void
): () => void {
  let ws: WebSocket | null = null;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let retryMs = 1000;
  let alive = true;

  const connect = () => {
    if (!alive) return;
    const proto = location.protocol === 'https:' ? 'wss' : 'ws';
    ws = new WebSocket(`${proto}://${location.host}/ws/events`);
    ws.onopen = () => {
      retryMs = 1000;
      onStatus(true);
    };
    ws.onclose = () => {
      onStatus(false);
      if (!alive) return;
      timer = setTimeout(connect, retryMs);
      retryMs = Math.min(10000, Math.round(retryMs * 1.5));
    };
    ws.onmessage = (msg) => {
      try {
        const parsed: unknown = JSON.parse(String(msg.data));
        if (isAuditEvent(parsed)) {
          onEvent(parsed);
        }
      } catch {
        // Ignore malformed websocket keepalive frames
      }
    };
  };

  connect();

  return () => {
    alive = false;
    if (timer !== null) clearTimeout(timer);
    ws?.close();
  };
}
