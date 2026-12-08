/**
 * Strangler Fig Contract Boundary (Cut #3): Console Catalog & Fixture Registry
 *
 * Hides all static console catalogs, theme presets, harness metadata, icon SVGs,
 * extension slot definitions, preset README mirrors, and initial state/equipment factories.
 */

import type { EquipmentRecord } from './workbenchEngineContract';

export interface IconCatalog {
  pause: string;
  play: string;
  bolt: string;
  star: string;
  lock: string;
  warn: string;
  check: string;
  socketOn: string;
  socketOff: string;
}

export interface ScenarioMeta {
  id: string;
  code: string;
  name: string;
  desc: string;
  tip: string;
}

export interface HarnessMeta {
  harness: string;
  short: string;
  name: string;
  tier: string;
  path: string;
}

export interface StylePreset {
  id: string;
  code: string;
  name: string;
  en: string;
  polarity: 'dark' | 'light';
  geometry: string;
  desc: string;
  swatches: string[];
  radius: string;
  ecg: string;
}

export interface ExtensionSlot {
  id: string;
  name: string;
  mountPoint: string;
  status: 'mounted' | 'reserved' | string;
  desc: string;
  enabled: boolean;
}

export interface ExtensionRegistry {
  slots: ExtensionSlot[];
}

export interface RemoteSyncRepoItem {
  id: string;
  name: string;
  kind: string;
  tokens: number;
  tools: number;
  version: string;
  pinned: boolean;
  change: string;
  detail: string;
}

export interface RemoteSyncRepo {
  id: string;
  provider: string;
  repo: string;
  url: string;
  localRef: string;
  remoteRef: string;
  stars: string;
  updatedAt: string;
  status: string;
  items: RemoteSyncRepoItem[];
}

export interface ConsoleUiState {
  theme: string;
  styleFilter: string;
  signalBusOn: boolean;
  juiceOn: boolean;
  audioProfile: string;
  motionLevel: string;
  density: string;
  tooltipMode: string;
  autoSnapshot: boolean;
  requireUnpinnedConfirm: boolean;
  scenario: string;
  selectedHarness: string;
  selectedDomain: string;
  quickFilter: string;
  searchQuery: string;
  viewMode: string;
  cursorIdx: number;
  docViewMode: string;
  docLoadingKey: string | null;
  activeDocFile: string | null;
  selectedEquipmentId: string | null;
  multiSelected: Set<string>;
  rightOpen: boolean;
  drawerOpen: boolean;
  drawerHeight: number;
  bayDiffMode: string;
  outOfSyncPaths: Set<string>;
  conflictError: { ok: false; code: string; message: string; retryable?: boolean; current_revision?: string } | null;
  pendingUnpinnedReq: { id: string; body: Record<string, unknown> } | null;
  coldStartPreview: boolean;
  animateRows: boolean;
  lastPulsedSocket: string | null;
  resonatingHost: string | null;
  soundOn: boolean;
  _bootCalDone?: boolean;
  wireStats: { calls: number; revChecked: number; lastRoute: string };
  remoteSync: {
    repoInput: string;
    loading: boolean;
    lastFetchedAt: string | null;
    liveSource: string | null;
    dryPlan: Record<string, unknown> | null;
    readmeDoc: Record<string, unknown> | null;
    readmeViewMode: string;
    repos: RemoteSyncRepo[];
  };
}

export interface CatalogRegistry {
  getIcons(): IconCatalog;
  getScenarioList(): ScenarioMeta[];
  getHarnessMeta(): HarnessMeta[];
  getStylePresets(): StylePreset[];
  createExtensionRegistry(): ExtensionRegistry;
  getRepoReadmeLibrary(): Record<string, string>;
  createDefaultUiState(): ConsoleUiState;
  createHealthyEquipment(): EquipmentRecord[];
  buildBloat40x80Equipment(): EquipmentRecord[];
  harnessPathsFromNames(names: readonly string[]): string[];
}
