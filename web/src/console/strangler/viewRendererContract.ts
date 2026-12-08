/**
 * Strangler Fig Contract Boundary (Cut #6): Console View Renderer
 *
 * Pure ViewModel & HTML template compiler for all 4 cockpit surfaces:
 * Header, Harness Rail, Left Sidebar, Guard Pod, Tactical Banners, Stage Toolbar,
 * Center Stage (Matrix / Cards / Settings / Remote-Sync / Policies / Extensions / Chassis),
 * Status Chips, Right Progressive Inspector Drawer, Bottom Console Drawer, and Bulk Bar.
 */

import type { ConsoleUiState, ExtensionRegistry } from './catalogRegistryContract';
import type { ProgressiveDoc } from './documentEngineContract';
import type { DiagnosticsState } from './simulatorEngineContract';
import type { EquipmentRecord, WorkbenchPayload } from './workbenchEngineContract';
import type {
  LaunchpadDraftState,
  LaunchpadStatusResponse,
  WorkspaceInspection,
  WorkspacesStateResponse,
} from '../../api/types';

export interface LiveDiffEntry {
  target_path: string;
  status: string;
  snapshot_sha?: string | null;
  current_sha?: string | null;
}

export interface ViewRenderContext {
  ui: ConsoleUiState;
  workbench: WorkbenchPayload;
  diagnostics: DiagnosticsState;
  extensionRegistry: ExtensionRegistry;
  liveDiff: LiveDiffEntry[];
  equipmentDocs: Map<string, ProgressiveDoc>;
  filteredEquipment: EquipmentRecord[];
  renderMarkdown?: (md: string) => string;
  workspacesState?: WorkspacesStateResponse | null;
  selectedWorkspaceId?: string | null;
  workspaceFilter?: string;
  workspaceSearch?: string;
  workspaceSelectedIds?: Set<string>;
  workspaceAddOpen?: boolean;
  launchpadStatus?: LaunchpadStatusResponse | null;
  launchpadDraft?: LaunchpadDraftState;
}

export interface HeaderViewPatch {
  simCurrentLabel: string;
  simMenuHtml: string;
  energySegmentsHtml: string;
  usedTokens: number;
  maxTokens: number;
  estimatedTools: number;
  budgetReadoutColor: string;
  budgetSubLabel: string;
  budgetPopoverHtml: string;
  syncWrapClass: string;
  syncLabel: string;
  syncSnapId: string;
  rightToggleActive: boolean;
}

export interface LeftSidebarViewPatch {
  profileActiveCount: string;
  loadoutStackHtml: string;
  domainTreeHtml: string;
}

export interface GuardPodViewPatch {
  ledClass: string;
  revShort: string;
  stageTeleText: string;
  guardMetaText: string;
  titleText: string;
  titleColor: string;
  guardBtnClass: string;
  guardBtnIconHtml: string;
  guardBtnLabel: string;
  gwBtnClass: string;
  gwBtnLabel: string;
}

export interface ToolbarViewPatch {
  hidden: boolean;
  matrixActive: boolean;
  cardsActive: boolean;
  quickFilterHtml: string;
}

export interface CenterStageViewPatch {
  html: string;
  counterText: string | null;
  initializedReadmeDoc: Record<string, unknown> | null;
  clearAnimateRows: boolean;
}

export interface RightSurfaceViewPatch {
  collapsed: boolean;
  showBackBtn: boolean;
  title: string;
  bodyHtml: string;
}

export interface BottomDrawerViewPatch {
  drawerHeightPx: number;
  gridVisible: boolean;
  toggleBtnText: string;
  diffStatText: string;
  diffStatColor: string;
  snapStatText: string;
  showExtBay: boolean;
  extBayHtml: string | null;
  diffRouteTagText: string | null;
  diffRouteTagColor: string | null;
  diffBodyHtml: string | null;
  wsBodyHtml: string | null;
  snapBodyHtml: string | null;
}

export interface BulkBarViewPatch {
  visible: boolean;
  countText: string;
}

export interface ViewRenderer {
  formatTtl(sec: number): string;
  assembleLaunchpadPrompt(
    draft: LaunchpadDraftState,
    workspaces?: WorkspaceInspection[]
  ): { prompt: string; title: string; repoPath: string | null; estTokens: number };
  renderHeaderView(ctx: ViewRenderContext): HeaderViewPatch;
  renderHarnessRailHtml(ctx: ViewRenderContext): string;
  renderLeftSidebarView(ctx: ViewRenderContext): LeftSidebarViewPatch;
  renderGuardPodView(ctx: ViewRenderContext): GuardPodViewPatch;
  renderBannersHtml(ctx: ViewRenderContext): string;
  renderToolbarView(ctx: ViewRenderContext): ToolbarViewPatch;
  renderStatusChipsHtml(item: EquipmentRecord, leases: Array<Record<string, unknown>>): string;
  renderCenterStageView(ctx: ViewRenderContext): CenterStageViewPatch;
  renderRightSurfaceView(ctx: ViewRenderContext): RightSurfaceViewPatch;
  renderBottomDrawerView(ctx: ViewRenderContext): BottomDrawerViewPatch;
  renderBulkBarView(ctx: ViewRenderContext): BulkBarViewPatch;
}
