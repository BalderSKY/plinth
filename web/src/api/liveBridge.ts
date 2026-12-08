import {
  applyLoadoutSet,
  applyWorkbench,
  bootstrapWorkspace,
  deleteSource,
  deleteWorkspace,
  fetchDiagnostics,
  fetchEquipmentDoc,
  fetchGenerationDiff,
  fetchWorkbench,
  fetchWorkspaces,
  fetchLaunchpadStatus,
  dispatchLaunchpad,
  gcGenerations,
  promoteLease,
  rejectProposal,
  revokeLease,
  rollbackGeneration,
  runEquipmentCommand,
  runGuardAction,
  runWorkspaceAoci,
  saveManifestToml,
  subscribeEvents,
  PlinthApiError,
  syncPstackGlobal,
  updateGateway,
  upsertSource,
  upsertWorkspace,
  approveProposal,
} from './client';
import type {
  ApiErrorCode,
  AuditEvent,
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

export interface LiveHydrateResult {
  workbench: WorkbenchState;
  diagnostics: DiagnosticsState;
  diff: GenerationDiffEntry[];
}

export interface LiveDispatchSuccess {
  ok: true;
  command: string;
  message: string;
  snapshot_id: string | null;
  workbench: WorkbenchState;
}

export interface LiveDispatchError {
  ok: false;
  status: number;
  code: ApiErrorCode;
  message: string;
  retryable: boolean;
  current_revision: string | null;
}

export type LiveDispatchResult = LiveDispatchSuccess | LiveDispatchError;

export interface LiveBridge {
  hydrate(opts?: { probe?: boolean; refresh?: boolean }): Promise<LiveHydrateResult>;
  fetchDiff(snapshotId: string): Promise<GenerationDiffEntry[]>;
  fetchDoc(id: string, file?: string | null): Promise<EquipmentDocResponse>;
  fetchWorkspaces(): Promise<WorkspacesStateResponse>;
  upsertWorkspace(body: WorkspaceUpsertReq): Promise<WorkspaceMutationResponse>;
  deleteWorkspace(id: string): Promise<WorkspaceMutationResponse>;
  bootstrapWorkspace(id: string, body: WorkspaceBootstrapReq): Promise<WorkspaceMutationResponse>;
  runWorkspaceAoci(id: string, body: WorkspaceAociReq): Promise<WorkspaceMutationResponse>;
  syncPstackGlobal(): Promise<WorkspaceMutationResponse>;
  fetchLaunchpadStatus(): Promise<LaunchpadStatusResponse>;
  dispatchLaunchpad(body: LaunchpadDispatchReq): Promise<LaunchpadDispatchResponse>;
  dispatch(
    method: string,
    path: string,
    body?: Record<string, unknown> | null
  ): Promise<LiveDispatchResult>;
  subscribe(
    onEvent: (ev: AuditEvent) => void,
    onStatus: (connected: boolean) => void
  ): () => void;
}

function toErrorResult(err: unknown): LiveDispatchError {
  if (err instanceof PlinthApiError) {
    return {
      ok: false,
      status: err.status,
      code: err.code,
      message: err.message,
      retryable: err.retryable,
      current_revision: err.currentRevision,
    };
  }
  return {
    ok: false,
    status: 500,
    code: 'INTERNAL_ERROR',
    message: err instanceof Error ? err.message : String(err),
    retryable: false,
    current_revision: null,
  };
}

export function createLiveBridge(): LiveBridge {
  return {
    async hydrate(opts?: { probe?: boolean; refresh?: boolean }): Promise<LiveHydrateResult> {
      const [workbench, diagnostics] = await Promise.all([
        fetchWorkbench(opts),
        fetchDiagnostics(),
      ]);
      const latestId = workbench.latest_snapshot_id ?? diagnostics.generations[0]?.id ?? null;
      let diff: GenerationDiffEntry[] = [];
      if (latestId) {
        try {
          diff = await fetchGenerationDiff(latestId);
        } catch {
          diff = [];
        }
      }
      return { workbench, diagnostics, diff };
    },

    async fetchDiff(snapshotId: string): Promise<GenerationDiffEntry[]> {
      return fetchGenerationDiff(snapshotId);
    },

    async fetchDoc(id: string, file?: string | null): Promise<EquipmentDocResponse> {
      return fetchEquipmentDoc(id, file);
    },

    async fetchWorkspaces(): Promise<WorkspacesStateResponse> {
      return fetchWorkspaces();
    },

    async upsertWorkspace(body: WorkspaceUpsertReq): Promise<WorkspaceMutationResponse> {
      return upsertWorkspace(body);
    },

    async deleteWorkspace(id: string): Promise<WorkspaceMutationResponse> {
      return deleteWorkspace(id);
    },

    async bootstrapWorkspace(
      id: string,
      body: WorkspaceBootstrapReq
    ): Promise<WorkspaceMutationResponse> {
      return bootstrapWorkspace(id, body);
    },

    async runWorkspaceAoci(id: string, body: WorkspaceAociReq): Promise<WorkspaceMutationResponse> {
      return runWorkspaceAoci(id, body);
    },

    async syncPstackGlobal(): Promise<WorkspaceMutationResponse> {
      return syncPstackGlobal();
    },

    async fetchLaunchpadStatus(): Promise<LaunchpadStatusResponse> {
      return fetchLaunchpadStatus();
    },

    async dispatchLaunchpad(body: LaunchpadDispatchReq): Promise<LaunchpadDispatchResponse> {
      return dispatchLaunchpad(body);
    },

    async dispatch(
      method: string,
      path: string,
      body?: Record<string, unknown> | null
    ): Promise<LiveDispatchResult> {
      try {
        const m = method.toUpperCase();
        const payload = body ?? {};

        if (m === 'POST' && path.startsWith('/api/v1/equipment/')) {
          const id = decodeURIComponent(path.slice('/api/v1/equipment/'.length));
          const res = await runEquipmentCommand(id, payload as unknown as EquipmentCommandReq);
          return { ...res, ok: true };
        }
        if (m === 'POST' && path.startsWith('/api/v1/sets/') && path.endsWith('/apply')) {
          const id = decodeURIComponent(
            path.slice('/api/v1/sets/'.length, path.length - '/apply'.length)
          );
          const res = await applyLoadoutSet(id, payload as unknown as SetApplyReq);
          return { ...res, ok: true };
        }
        if (m === 'POST' && path === '/api/v1/gateway') {
          const res = await updateGateway(payload as unknown as GatewayCommandReq);
          return { ...res, ok: true };
        }
        if (m === 'POST' && path.startsWith('/api/v1/guard/')) {
          const action = path.slice('/api/v1/guard/'.length) as
            | 'pause'
            | 'resume'
            | 'reset_breakers';
          const res = await runGuardAction(action, payload as unknown as GuardActionReq);
          return { ...res, ok: true };
        }
        if (m === 'POST' && path === '/api/v1/apply') {
          const res = await applyWorkbench();
          return { ...res, ok: true };
        }
        if (m === 'POST' && path === '/api/v1/generations/rollback') {
          const res = await rollbackGeneration(payload as unknown as RollbackReq);
          return { ...res, ok: true };
        }
        if (m === 'POST' && path === '/api/v1/generations/gc') {
          const res = await gcGenerations(payload as unknown as GcReq);
          return { ...res, ok: true };
        }
        if (m === 'PUT' && path === '/api/v1/manifest/toml') {
          const res = await saveManifestToml(payload as unknown as ManifestTomlReq);
          return { ...res, ok: true };
        }
        if (m === 'POST' && path === '/api/v1/sources') {
          const res = await upsertSource(payload as unknown as SourceUpsertReq);
          return { ...res, ok: true };
        }
        if (m === 'DELETE' && path.startsWith('/api/v1/sources/')) {
          const id = decodeURIComponent(path.slice('/api/v1/sources/'.length));
          const res = await deleteSource(id);
          return { ...res, ok: true };
        }
        if (m === 'POST' && path.startsWith('/api/v1/leases/') && path.endsWith('/promote')) {
          const id = decodeURIComponent(
            path.slice('/api/v1/leases/'.length, path.length - '/promote'.length)
          );
          const res = await promoteLease(id);
          return { ...res, ok: true };
        }
        if (m === 'DELETE' && path.startsWith('/api/v1/leases/')) {
          const id = decodeURIComponent(path.slice('/api/v1/leases/'.length));
          const res = await revokeLease(id);
          return { ...res, ok: true };
        }
        if (m === 'POST' && path.startsWith('/api/v1/proposals/') && path.endsWith('/approve')) {
          const id = decodeURIComponent(
            path.slice('/api/v1/proposals/'.length, path.length - '/approve'.length)
          );
          const res = await approveProposal(id);
          return { ...res, ok: true };
        }
        if (m === 'POST' && path.startsWith('/api/v1/proposals/') && path.endsWith('/reject')) {
          const id = decodeURIComponent(
            path.slice('/api/v1/proposals/'.length, path.length - '/reject'.length)
          );
          const res = await rejectProposal(id);
          return { ...res, ok: true };
        }

        return {
          ok: false,
          status: 404,
          code: 'NOT_FOUND',
          message: `Unsupported route: ${m} ${path}`,
          retryable: false,
          current_revision: null,
        };
      } catch (err) {
        return toErrorResult(err);
      }
    },

    subscribe(
      onEvent: (ev: AuditEvent) => void,
      onStatus: (connected: boolean) => void
    ): () => void {
      return subscribeEvents(onEvent, onStatus);
    },
  };
}
