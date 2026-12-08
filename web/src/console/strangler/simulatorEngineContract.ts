/**
 * Strangler Fig Contract Boundary (Cut #4): Offline Simulator & Mock API v1 Engine
 *
 * Hides all offline stress-scenario construction and Mock API v1 state transitions,
 * keeping clock & revision generation strictly injected for 100% deterministic testing.
 */

import type { WorkbenchPayload } from './workbenchEngineContract';

export interface GenerationEntry {
  id: string;
  created_at: string;
  reason: string;
  manifest_hash: string;
}

export interface DiagnosticsState {
  generations: GenerationEntry[];
  manifest_toml: string;
}

export interface SimulatorClock {
  nextRevision(): string;
  nextManifestHash(): string;
  formatTimeHHMMSS(): string;
  formatEventTs(): string;
}

export interface SimulatorState {
  workbench: WorkbenchPayload;
  diagnostics: DiagnosticsState;
  outOfSyncPaths: Set<string>;
  conflictError: {
    ok: false;
    code: string;
    message: string;
    retryable?: boolean;
    current_revision?: string;
  } | null;
  wireStats: {
    calls: number;
    revChecked: number;
    lastRoute: string;
  };
  eventSeq: number;
}

export interface SimulatorUiEffect {
  type: 'toast' | 'dock_echo' | 'sound' | 'open_unpinned_modal' | 'render_all' | 'render_bottom_drawer';
  message?: string;
  level?: 'ok' | 'warn';
  soundKind?: string;
  item?: Record<string, unknown>;
  body?: Record<string, unknown>;
}

export interface SimulatorDispatchResult {
  response: Record<string, unknown>;
  effects: SimulatorUiEffect[];
}

export interface ScenarioBuildResult {
  workbench: WorkbenchPayload;
  diagnostics: DiagnosticsState;
  outOfSyncPaths: string[];
  rightOpen: boolean;
  drawerOpen: boolean;
  forceAllDomain: boolean;
  dockEcho: string;
}

export interface SimulatorEngine {
  buildScenarioState(scenarioName: string): ScenarioBuildResult;
  pushGeneration(state: SimulatorState, reason: string, clock: SimulatorClock): string;
  logAuditEvent(
    state: SimulatorState,
    eventType: string,
    harness: string,
    targetPath: string,
    detail: string,
    latencyMs: number,
    healed: boolean,
    clock: SimulatorClock
  ): void;
  dispatchApiV1(
    state: SimulatorState,
    method: string,
    path: string,
    body: Record<string, unknown> | null,
    clock: SimulatorClock
  ): SimulatorDispatchResult;
}
