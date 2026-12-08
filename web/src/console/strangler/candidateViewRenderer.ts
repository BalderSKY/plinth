/**
 * Clean-Room Candidate Implementation (Cut #6): Console View Renderer
 *
 * Pure ViewModel & HTML template compiler for all 4 cockpit surfaces:
 * Header, Harness Rail, Left Sidebar, Guard Pod, Tactical Banners, Stage Toolbar,
 * Center Stage (Remote-Sync / Settings / Policies / Extensions / Empty-Bare / Chassis / Matrix / Cards),
 * Status Chips, Right Progressive Inspector Drawer, Bottom Console Drawer, and Bulk Bar.
 */

import type { LaunchpadDraftState, WorkspaceInspection } from '../../api/types';
import { catalogRegistryFacade } from './catalogRegistryFacade';
import type { ExtensionRegistry, HarnessMeta, RemoteSyncRepo } from './catalogRegistryContract';
import { documentEngineFacade } from './documentEngineFacade';
import type { EquipmentRecord, WorkbenchPayload } from './workbenchEngineContract';
import type {
  BottomDrawerViewPatch,
  BulkBarViewPatch,
  CenterStageViewPatch,
  GuardPodViewPatch,
  HeaderViewPatch,
  LeftSidebarViewPatch,
  RightSurfaceViewPatch,
  ToolbarViewPatch,
  ViewRenderContext,
  ViewRenderer,
} from './viewRendererContract';

interface GuardState {
  paused?: boolean;
  total_heals?: number;
  open_breakers?: string[];
  heals_applied?: number;
  heal_count?: number;
  auto_heals?: number;
  heals?: number;
}

interface LeaseEntry {
  id?: string;
  equipment_id?: string;
  agent?: string;
  target_harness?: string;
  harness?: string;
  ttl_remaining_secs?: number;
  remaining_secs?: number;
  ttl_secs?: number;
}

interface ProposalEntry {
  id?: string;
  agent_id?: string;
  agent?: string;
  target_id?: string;
  equipment_id?: string;
  equipment?: string;
  token_delta?: number;
  delta_tokens?: number;
  affected_paths?: string[];
  summary?: string;
  reason?: string;
  status?: string;
}

const esc = (v: unknown): string => documentEngineFacade.escapeHtml(v);
const escHtml = esc;
const escAttr = (v: unknown): string => documentEngineFacade.escapeAttr(v);

function getMdRenderer(ctx: ViewRenderContext): (md: string) => string {
  return ctx.renderMarkdown ?? ((md: string) => documentEngineFacade.renderMarkdownToHtml(md));
}

function getStringArray(v: unknown): string[] {
  if (Array.isArray(v)) return v.map(x => String(x));
  return [];
}

function getGuard(wb: WorkbenchPayload): GuardState {
  const g = (wb.guard ?? wb.drift_guard ?? {}) as GuardState;
  return g && typeof g === 'object' ? g : {};
}

function getOpenBreakers(wb: WorkbenchPayload): string[] {
  const raw = getGuard(wb).open_breakers;
  return Array.isArray(raw) ? raw.map(String) : [];
}

function getLeases(wb: WorkbenchPayload): LeaseEntry[] {
  const raw = wb.leases;
  return Array.isArray(raw) ? (raw as LeaseEntry[]) : [];
}

function getProposals(wb: WorkbenchPayload): ProposalEntry[] {
  const raw = wb.proposals;
  return Array.isArray(raw) ? (raw as ProposalEntry[]) : [];
}

function isExtensionEnabled(registry: ExtensionRegistry, id: string): boolean {
  return Boolean(registry.slots.find(s => s.id === id)?.enabled);
}

function isLockedEquipment(item: EquipmentRecord): boolean {
  return (
    (Array.isArray(item.effects) && item.effects.includes('locked')) ||
    Boolean(item.locked)
  );
}

function isUnpinnedEquipment(item: EquipmentRecord): boolean {
  const sc = item.supply_chain as { pinned?: boolean } | null | undefined;
  return (
    (Array.isArray(item.effects) && item.effects.includes('unpinned')) ||
    Boolean(item.unpinned) ||
    Boolean(item.unpinned_version) ||
    (sc != null && sc.pinned === false)
  );
}

function isMissingEnvEquipment(item: EquipmentRecord): boolean {
  return (
    (Array.isArray(item.effects) &&
      item.effects.some(e => e === 'missing_env' || e.startsWith('missing_env:'))) ||
    item.status === 'missing_env' ||
    item.health_status === 'missing_env'
  );
}

function getMissingEnvVar(item: EquipmentRecord): string {
  if (typeof item.missing_env === 'string' && item.missing_env.length > 0) {
    return item.missing_env;
  }
  if (Array.isArray(item.missing_env) && item.missing_env.length > 0) {
    return String(item.missing_env[0]);
  }
  if (Array.isArray(item.effects)) {
    const tagged = item.effects.find(e => e.startsWith('missing_env:'));
    if (tagged) return tagged.slice('missing_env:'.length);
  }
  const envVars = getStringArray(item.env_vars);
  if (envVars.length > 0) return envVars[0];
  return 'API_KEY';
}

function isQuarantinedEquipment(item: EquipmentRecord): boolean {
  return (
    (Array.isArray(item.effects) && item.effects.includes('quarantined')) ||
    item.status === 'quarantined' ||
    item.health_status === 'quarantined' ||
    item.ownership === 'quarantined'
  );
}

function isCorruptedEquipment(item: EquipmentRecord): boolean {
  return (
    (Array.isArray(item.effects) && item.effects.includes('corrupted')) ||
    item.status === 'corrupted' ||
    item.health_status === 'corrupted'
  );
}

function hasEquipmentIssue(item: EquipmentRecord): boolean {
  return Array.isArray(item.effects) && item.effects.some(ef => ef !== 'locked' && ef !== 'unpinned');
}

function isHarnessDrifted(
  wb: WorkbenchPayload,
  outOfSyncPaths: Set<string>,
  harness: string,
  path: string
): boolean {
  const harnesses = Array.isArray(wb.harnesses)
    ? (wb.harnesses as Array<{ harness?: string; status?: string }>)
    : [];
  const hObj = harnesses.find(x => x.harness === harness);
  return Boolean((hObj && hObj.status === 'drifted') || outOfSyncPaths.has(path));
}

function isHarnessLeased(harness: string, leases: readonly LeaseEntry[]): boolean {
  return leases.some(l => String(l.agent ?? '').includes(harness));
}

function buildToggleClass(item: EquipmentRecord): string {
  const cls = ['mech-toggle'];
  if (item.ownership === 'equipped') cls.push('on');
  else if (item.ownership === 'leased') cls.push('leased');
  if (isLockedEquipment(item)) cls.push('locked');
  return cls.join(' ');
}

function formatTomlStringList(items: readonly string[]): string {
  return `[${items.map(v => `"${v}"`).join(', ')}]`;
}

export function formatTtl(sec: number): string {
  return `${Math.floor(sec / 60)}分${String(sec % 60).padStart(2, '0')}秒`;
}

// ============================================================================
// Surface 1: Header Bar
// ============================================================================

function renderHeaderSurface(ctx: ViewRenderContext): HeaderViewPatch {
  const { ui, workbench, diagnostics } = ctx;
  const scenarios = catalogRegistryFacade.getScenarioList();
  const currentScenario = scenarios.find(s => s.id === ui.scenario) || scenarios[0];

  const simMenuHtml = scenarios
    .map(
      s => `
      <button type="button" class="sim-opt ${s.id === ui.scenario ? 'active' : ''}" onclick="loadScenario('${s.id}')" data-tip-title="${s.code} · ${s.name}" data-tip-meta="${s.desc}" data-tip="${s.tip}">
        <span>${s.code} · ${s.name}</span>
        <span style="color:var(--ink-2);font-size:10px;">${s.desc}</span>
      </button>
    `
    )
    .join('');

  const w = workbench.weight;
  const totalSegs = 20;
  const litCount = Math.min(totalSegs, Math.max(1, Math.round((w.pct / 100) * totalSegs)));
  const segTone = w.tier === 'overloaded' ? 'overload' : w.tier === 'medium' ? 'warn' : '';
  const tierText = w.tier === 'overloaded' ? '超载告警' : w.tier === 'medium' ? '中载注意' : '轻载健康';

  let energySegmentsHtml = '';
  for (let i = 0; i < totalSegs; i++) {
    energySegmentsHtml += `<div class="energy-seg ${i < litCount && w.used_tokens > 0 ? 'lit ' + segTone : ''}" style="--seg-d:${i * 14}ms;"></div>`;
  }

  const usedTokens = w.used_tokens;
  const maxTokens = w.max_tokens;
  const estimatedTools = w.estimated_tools;
  const pct = w.pct;
  const budgetReadoutColor = w.tier === 'overloaded' ? 'var(--red)' : 'var(--ink-0)';
  const budgetSubLabel = `启动上下文预算 · ${pct}% ${tierText}`;

  const topConsumers = workbench.equipment
    .filter(e => e.ownership === 'equipped' || e.ownership === 'leased')
    .slice()
    .sort((a, b) => b.weight.tokens - a.weight.tokens)
    .slice(0, 6);

  const popoverListHtml =
    topConsumers.length > 0
      ? topConsumers
          .map(
            e => `
        <div style="display:flex;justify-content:space-between;font-family:var(--font-mono);font-size:11px;padding:4px 0;border-bottom:1px solid rgba(255,255,255,0.05);">
          <span>${e.name}</span>
          <span style="color:var(--ink-2);">${e.weight.tokens}t · ${e.weight.tools} 工具</span>
        </div>
      `
          )
          .join('')
      : `<div style="color:var(--ink-2);">当前无启用能力</div>`;

  const budgetPopoverHtml = `
      <div style="font-size:11px;color:var(--red);font-weight:700;margin-bottom:8px;">启动上下文占用排行（当前 ${pct}%）</div>
      ${popoverListHtml}
    `;

  const dirtyCount = ui.outOfSyncPaths.size;
  const syncWrapClass = dirtyCount > 0 ? 'dirty' : '';
  const syncLabel = dirtyCount > 0 ? `写入同步 · ${dirtyCount} 项待对齐` : '已同步 · 0 漂移';
  const syncSnapId = workbench.latest_snapshot_id || '待命';

  return {
    simCurrentLabel: `${currentScenario.code} · ${currentScenario.name}`,
    simMenuHtml,
    energySegmentsHtml,
    usedTokens,
    maxTokens,
    estimatedTools,
    budgetReadoutColor,
    budgetSubLabel,
    budgetPopoverHtml,
    syncWrapClass,
    syncLabel,
    syncSnapId,
    rightToggleActive: Boolean(ui.rightOpen),
  };
}

// ============================================================================
// Surface 2: Leftmost Harness Rail
// ============================================================================

function renderHarnessRailSurface(ctx: ViewRenderContext): string {
  const { ui, workbench } = ctx;
  const harnesses = catalogRegistryFacade.getHarnessMeta();
  const leases = getLeases(workbench);

  const itemsHtml = harnesses
    .map((h, idx) => {
      const isSelected = ui.selectedHarness === h.harness;
      const isDrifted = isHarnessDrifted(workbench, ui.outOfSyncPaths, h.harness, h.path);
      const isResonating = ui.resonatingHost === h.harness;
      const isBootCal = !ui._bootCalDone;
      const hasLease = isHarnessLeased(h.harness, leases);

      const dotCls = isDrifted ? 'drifted' : hasLease ? 'leased' : '';
      const tipState = isDrifted
        ? '与期望态存在差异，待写入对齐。'
        : hasLease
          ? '存在运行中的 Agent 临时租约。'
          : '与 Manifest 字节级一致。';

      return `
        <div class="rail-wrap ${isSelected ? 'active' : ''} ${isDrifted ? 'drifted' : ''} ${isResonating ? 'resonating' : ''} ${isBootCal ? 'boot-cal' : ''}" style="--boot-d:${idx * 55}ms;" data-harness-rail="${h.harness}">
          <span class="rail-laser"></span>
          <div class="rail-btn-frame">
            <button type="button" class="rail-btn" onclick="selectHarness('${h.harness}')" data-tip-title="${h.name}" data-tip-meta="${h.path}" data-tip="点击只看投射到 ${h.name} 的能力。当前状态：${tipState}">
              <span>${h.short}</span><span class="rail-tier">${h.tier}</span>
              <span class="rail-dot ${dotCls}"></span>
            </button>
          </div>
        </div>
      `;
    })
    .join('');

  return `
      <span class="rail-code">宿主</span>
      <div class="rail-wrap ${ui.selectedHarness === 'ALL' ? 'active' : ''}">
        <span class="rail-laser"></span>
        <div class="rail-btn-frame">
          <button type="button" class="rail-btn" onclick="selectHarness('ALL')" data-tip-title="全部受控宿主" data-tip-meta="共 ${harnesses.length} 个客户端" data-tip="全局视图：同时展示并管理本机全部 ${harnesses.length} 个 AI 编码宿主的能力挂载与同步状态。">
            <svg width="13" height="13" viewBox="0 0 16 16" fill="none"><polygon points="8,1 15,8 8,15 1,8" stroke="currentColor" stroke-width="1.5"/><rect x="6.5" y="6.5" width="3" height="3" fill="currentColor"/></svg>
            <span class="rail-tier" style="margin-top:2px;">全部</span>
          </button>
        </div>
      </div>
      <div class="rail-sep"></div>
    ${itemsHtml}
      <div style="flex:1;"></div>
      <div class="rail-btn-frame">
        <button type="button" class="rail-btn" onclick="openSourcesModal()" data-tip-title="管理能力仓库源" data-tip-meta="POST /api/v1/sources" data-tip="添加或移除本地目录、Git 仓库或远程 JSON 索引，扩展可用的 MCP 与 Skill 仓库。">
          <svg width="13" height="13" viewBox="0 0 14 14" fill="none"><path d="M7 2V12M2 7H12" stroke="currentColor" stroke-width="1.6"/></svg>
        </button>
      </div>
    `;
}

// ============================================================================
// Surface 3: Left Sidebar (Loadouts + Domain Tree)
// ============================================================================

function renderLeftSidebarSurface(ctx: ViewRenderContext): LeftSidebarViewPatch {
  const { ui, workbench, extensionRegistry } = ctx;
  const stylePresets = catalogRegistryFacade.getStylePresets();

  const profileActiveCount = `${workbench.weight.equipped_mcps + workbench.weight.equipped_skills} 项启用`;

  const loadoutStackHtml = workbench.sets
    .map(s => {
      const isActive = Boolean(s.active);
      const estTokens = s.est_tokens;
      const delta = Number(s.delta_tokens ?? 0);
      const deltaCls = isActive ? '' : delta <= 0 ? 'save' : 'cost';
      const deltaText = isActive
        ? `${estTokens}t`
        : delta <= 0
          ? `${delta}t`
          : `+${delta}t`;
      const desc = s.desc || '';
      const setName = s.label || s.name || s.id;
      return `
        <button type="button" class="loadout-slot ${isActive ? 'active' : ''}" onclick="handleApplySet('${s.id}')" data-tip-title="预设：${setName}" data-tip-meta="${estTokens}t" data-tip="${escAttr(desc)}。点击一键切换并自动创建快照备份。">
          <span class="loadout-name">${setName}</span>
          <span class="loadout-delta ${deltaCls}">${deltaText}</span>
        </button>
      `;
    })
    .join('');

  const allItems = workbench.equipment;
  const mcpItems = allItems.filter(e => e.kind === 'mcp');
  const mcpActive = workbench.weight.equipped_mcps;
  const skillItems = allItems.filter(e => e.kind === 'skill');
  const skillActive = workbench.weight.equipped_skills;
  const stashedCount = allItems.filter(e => e.ownership === 'stashed').length;

  const coreDomains = [
    {
      id: 'all',
      label: '全部能力',
      count: `${allItems.length}`,
      tip: '展示当前作用域下的所有 MCP 工具、Skill 工作流与停用项。',
    },
    {
      id: 'mcp',
      label: 'MCP 服务',
      count: `${mcpActive}/${mcpItems.length}`,
      tip: '外部工具协议服务（如代码图谱、文档检索、数据库），向 Agent 暴露可执行工具。',
    },
    {
      id: 'skill',
      label: 'Skills 工作流',
      count: `${skillActive}/${skillItems.length}`,
      tip: '轻量级规范与专家流程（如 TDD、系统调试），仅消耗极少 Token。',
    },
    {
      id: 'chassis',
      label: '内核守卫',
      count: `${Array.isArray(workbench.chassis) ? workbench.chassis.length : 0}`,
      tip: '底层零开销安全钩子（如行级哈希校验、明文密钥防泄漏），始终锁定生效。',
    },
    {
      id: 'warehouse',
      label: '停用仓库',
      count: `${stashedCount}`,
      tip: '已收录但当前未挂载到任何宿主的备选能力，不占用启动上下文预算。',
    },
  ];

  const updatableRepoCount = ui.remoteSync.repos.filter(
    r => r.status !== 'synced' && r.status !== 'up_to_date'
  ).length;
  const enabledExtCount = extensionRegistry.slots.filter(s => s.enabled).length;
  const curStyle = stylePresets.find(s => s.id === ui.theme) || stylePresets[0];
  const policyLabel = workbench.agent_api.mode === 'direct_apply' ? '直通制' : '审批制';

  const wsList = ctx.workspacesState?.workspaces || [];
  const wsRegisteredCount = wsList.filter(w => w.registered).length;
  const wsBadge = wsList.length > 0 ? `${wsRegisteredCount}/${wsList.length}` : '管理';
  const lpBadge = ctx.launchpadStatus?.ls_connected ? 'LS 已连' : '发射台';

  const extDomains = [
    {
      id: 'launchpad',
      label: 'Prompt 发射台',
      count: lpBadge,
      tip: 'Agent 超控提示词发射台：选仓库 + 模板 + 约束芯片 + 一句话需求，实时拼装高信噪比 Prompt，一键复制或直连 Antigravity 端口拉起新会话。',
    },
    {
      id: 'workspaces',
      label: '仓库工作区',
      count: wsBadge,
      tip: '统一可视化管理本机各 Git 仓库的 AGENTS.md、CONTEXT.md、AOCI 认知地图、项目级 .mcp.json 与 Pre-commit 护栏。',
    },
    {
      id: 'remote-sync',
      label: 'GitHub 与源更新',
      count: updatableRepoCount > 0 ? `${updatableRepoCount} 可更` : '已最新',
      tip: '通过 GitHub 公开 API 与多源索引先 Dry-Run 只读拉取最新版本号、SHA 与工具变更差异，确认后再原子更新并自动建快照。',
    },
    {
      id: 'policies',
      label: '协同策略与配额',
      count: policyLabel,
      tip: '集中配置 Agent 协作权限（审批制 vs 直通制）、临时租约默认有效期与受保护锁定列表。',
    },
    {
      id: 'extensions',
      label: '扩展插槽中心',
      count: `${enabledExtCount}/${extensionRegistry.slots.length}`,
      tip: '面向未来演进的微内核插件槽位：可实时动态挂载或卸载诊断舱、检视卡片与配色主题。',
    },
    {
      id: 'settings',
      label: '系统设置与风格',
      count: curStyle.name.slice(0, 4),
      tip: '打开独立设置子界面：在 10 种截然不同的高定视觉风格间实时切换，并定制动效引擎、行高密度与控制面运行护栏。',
    },
  ];

  const coreButtonsHtml = coreDomains
    .map(
      d => `
        <button type="button" class="domain-btn ${ui.selectedDomain === d.id ? 'active' : ''}" onclick="selectDomain('${d.id}')" data-tip-title="${d.label}" data-tip-meta="共 ${d.count}" data-tip="${d.tip}">
          <span>${d.label}</span>
          <span class="domain-count">${d.count}</span>
        </button>
      `
    )
    .join('');

  const extButtonsHtml = extDomains
    .map(
      d => `
        <button type="button" class="domain-btn ${ui.selectedDomain === d.id ? 'active' : ''}" onclick="selectDomain('${d.id}')" data-tip-title="${d.label}" data-tip-meta="可扩展模块" data-tip="${d.tip}">
          <span>${d.label}</span>
          <span class="domain-count">${d.count}</span>
        </button>
      `
    )
    .join('');

  const domainTreeHtml = `
      <div class="section-kicker"><span><em>02</em>能力分类</span></div>
      ${coreButtonsHtml}
      <div class="ext-divider"></div>
      <div class="section-kicker"><span><em>03</em>扩展与策略</span></div>
      ${extButtonsHtml}
    `;

  return {
    profileActiveCount,
    loadoutStackHtml,
    domainTreeHtml,
  };
}

// ============================================================================
// Surface 4: Guard Pod (Bottom-Left Status Pod)
// ============================================================================

function renderGuardPodSurface(ctx: ViewRenderContext): GuardPodViewPatch {
  const { ui, workbench } = ctx;
  const icons = catalogRegistryFacade.getIcons();
  const guard = getGuard(workbench);
  const openBreakers = getOpenBreakers(workbench);
  const tripped = openBreakers.length > 0;
  const paused = Boolean(guard.paused);
  const heals = guard.total_heals ?? 0;
  const rev = workbench.revision || '';
  const revShort = rev.slice(0, 12);
  const rev10 = rev.slice(0, 10);
  const harnessesArr = Array.isArray(workbench.harnesses)
    ? (workbench.harnesses as Array<{ status?: string }>)
    : [];
  const driftedN = harnessesArr.filter(h => h.status === 'drifted').length + ui.outOfSyncPaths.size;

  const ledClass = 'led ' + (tripped ? 'tripped' : paused ? 'paused' : '');
  let stageTeleText: string;
  if (tripped) stageTeleText = `熔断告警 · ${openBreakers.length} 宿主锁定`;
  else if (driftedN > 0) stageTeleText = `待写入对齐 · ${driftedN} 处变更`;
  else stageTeleText = `系统标称 · 60Hz 锁定 · ${rev10}`;

  const guardMetaText = tripped ? '已熔断' : `自愈 ${heals} 次`;
  let titleText = '防漂移守护';
  let titleColor = '#F4F6FA';
  let guardBtnClass = 'pod-key';
  let guardBtnIconHtml = icons.pause;
  let guardBtnLabel = '暂停';

  if (tripped) {
    titleText = '断路器熔断';
    titleColor = '#FF8DA0';
    guardBtnClass = 'pod-key on-red';
    guardBtnIconHtml = icons.bolt;
    guardBtnLabel = '复位';
  } else if (paused) {
    titleText = '守护已暂停';
    titleColor = 'var(--amber)';
    guardBtnClass = 'pod-key on-amber';
    guardBtnIconHtml = icons.play;
    guardBtnLabel = '恢复';
  }

  const gwOn = Boolean(workbench.gateway.enabled);
  const gwBtnClass = `pod-key ${gwOn ? 'on-cyan' : ''}`;
  const gwBtnLabel = gwOn ? '网关已开' : '网关';

  return {
    ledClass,
    revShort,
    stageTeleText,
    guardMetaText,
    titleText,
    titleColor,
    guardBtnClass,
    guardBtnIconHtml,
    guardBtnLabel,
    gwBtnClass,
    gwBtnLabel,
  };
}

// ============================================================================
// Surface 5: Tactical Banners
// ============================================================================

function renderBannersSurface(ctx: ViewRenderContext): string {
  const { ui, workbench } = ctx;
  const blocks: string[] = [];

  for (const p of getProposals(workbench)) {
    const propId = String(p.id ?? '');
    const agent = String(p.agent ?? '');
    const targetId = String(p.target_id ?? '');
    const deltaTokens = Number(p.delta_tokens ?? 0);
    const summary = String(p.summary ?? '');
    blocks.push(`
        <div class="tactical-banner warn">
          <div>
            <strong style="color:var(--amber);">Agent 变更提案</strong> ·
            <strong>${esc(agent)}</strong> 请求启用 <strong>${esc(targetId)}</strong>（+${deltaTokens}t · 影响 ~/.codex/config.toml）：「${esc(summary)}」
          </div>
          <div style="display:flex;gap:6px;">
            <button type="button" class="btn-tac white" onclick="apiDecideProposal('${propId}', 'approve')" data-tip-title="批准并写入提案" data-tip="同意 ${escAttr(agent)} 的请求，将 ${escAttr(targetId)} 写入 env.toml 并自动生成快照。">批准写入</button>
            <button type="button" class="btn-tac ghost" onclick="apiDecideProposal('${propId}', 'reject')" data-tip-title="拒绝提案" data-tip="无损驳回此次请求，本机配置保持原样。">拒绝</button>
          </div>
        </div>
      `);
  }

  for (const l of getLeases(workbench)) {
    const leaseId = String(l.id ?? '');
    const agent = String(l.agent ?? '');
    const equipId = String(l.equipment_id ?? '');
    const remaining = Number(l.ttl_remaining_secs ?? 0);
    blocks.push(`
        <div class="tactical-banner cyan">
          <div>
            <strong style="color:var(--cyan);" data-lease-ttl="${leaseId}">临时会话租约 · ${formatTtl(remaining)}</strong> ·
            <strong>${esc(agent)}</strong> 临时挂载 <strong>${esc(equipId)}</strong>（到期自动卸载，不改写 env.toml）
          </div>
          <div style="display:flex;gap:6px;">
            <button type="button" class="btn-tac cyan" onclick="apiPromoteLease('${leaseId}')" data-tip-title="转为持久配置" data-tip="将此临时工具正式写入 env.toml，以后启动时长期保留。">持久转正</button>
            <button type="button" class="btn-tac ghost" onclick="apiRevokeLease('${leaseId}')" data-tip-title="立即撤销租约" data-tip="立刻终止该会话的临时访问权限并卸载工具。">一键撤销</button>
          </div>
        </div>
      `);
  }

  if (ui.conflictError) {
    blocks.push(`
        <div class="tactical-banner warn">
          <div><strong>并发版本冲突（HTTP 409）</strong> · ${esc(ui.conflictError.message)}，已阻止静默覆盖以保护你的当前编辑。</div>
          <button type="button" class="btn-tac red" onclick="resolveConflict()" data-tip-title="同步最新修订号" data-tip="拉取最新版本号并继续操作。">同步最新版本</button>
        </div>
      `);
  }

  const openBreakers = getOpenBreakers(workbench);
  if (openBreakers.length > 0) {
    blocks.push(`
        <div class="tactical-banner danger">
          <div><strong>断路器已熔断</strong> · 检测到外部进程高频篡改 ${openBreakers.join(', ')}，已自动切断回写防止死循环。</div>
          <button type="button" class="btn-tac red" onclick="apiResetBreakers()" data-tip-title="复位断路器并自愈" data-tip="按 Manifest 标准配置覆盖修复损坏文件并重新开启守护。">一键复位并自愈</button>
        </div>
      `);
  }

  if (workbench.weight.tier === 'overloaded') {
    blocks.push(`
        <div class="tactical-banner danger">
          <div><strong>启动上下文超载（${workbench.weight.pct}%）</strong> · ${workbench.equipment.length} 项能力超出 ${workbench.weight.max_tokens.toLocaleString()}t 预算上限，会挤占编码推理窗口。</div>
          <div style="display:flex;gap:6px;">
            <button type="button" class="btn-tac ghost" onclick="handleGatewayEnableForBloat()" data-tip-title="开启网关懒加载" data-tip="保持能力可用但仅将常驻槽工具放入启动上下文，大幅降低 Token 占用。">开启网关懒加载</button>
            <button type="button" class="btn-tac red" onclick="handleApplySet('lean-daily')" data-tip-title="切换极简预设" data-tip="一键切换至 lean-daily 预设（1,282t），并自动备份当前状态。">切换极简预设</button>
          </div>
        </div>
      `);
  }

  return blocks.join('');
}

// ============================================================================
// Surface 6: Stage Toolbar
// ============================================================================

function renderToolbarSurface(ctx: ViewRenderContext): ToolbarViewPatch {
  const { ui, workbench } = ctx;
  const icons = catalogRegistryFacade.getIcons();

  const hidden =
    ui.selectedDomain === 'launchpad' ||
    ui.selectedDomain === 'workspaces' ||
    ui.selectedDomain === 'remote-sync' ||
    ui.selectedDomain === 'policies' ||
    ui.selectedDomain === 'extensions' ||
    ui.selectedDomain === 'settings' ||
    (ui.scenario === 'empty_bare' && workbench.equipment.length === 0);

  const matrixActive = ui.viewMode === 'matrix';
  const cardsActive = ui.viewMode === 'cards';

  if (hidden) {
    return {
      hidden: true,
      matrixActive,
      cardsActive,
      quickFilterHtml: '',
    };
  }

  const issueCount = workbench.equipment.filter(hasEquipmentIssue).length;
  const tabs = [
    {
      id: 'all',
      extraCls: '',
      tip: '显示当前分类下的所有能力项。',
      label: '全部',
    },
    {
      id: 'active',
      extraCls: '',
      tip: '只显示已挂载或处于临时租约中的活跃能力。',
      label: '已启用',
    },
    {
      id: 'hotbar',
      extraCls: '',
      tip: '只显示钉入网关常驻槽（Hotbar）的核心高频工具。',
      label: `${icons.star}<span>常驻槽</span>`,
    },
    {
      id: 'issues',
      extraCls: issueCount > 0 ? 'alert-tab' : '',
      tip: '只显示存在环境变量缺失、安全封存或配置漂移的异常项。',
      label: `${issueCount > 0 ? icons.warn : ''}<span>告警${issueCount > 0 ? ` (${issueCount})` : ''}</span>`,
    },
  ];

  const quickFilterHtml =
    tabs
      .map(
        t => `
      <button type="button" class="filter-tab ${t.extraCls} ${ui.quickFilter === t.id ? 'active' : ''}" onclick="setQuickFilter('${t.id}')" data-tip-title="状态筛选" data-tip="${t.tip}">${t.label}</button>
    `
      )
      .join('') + `<span id="filter-glide-bar" aria-hidden="true"></span>`;

  return {
    hidden: false,
    matrixActive,
    cardsActive,
    quickFilterHtml,
  };
}

// ============================================================================
// Shared: Status Chips
// ============================================================================

function renderStatusChips(
  item: EquipmentRecord,
  leases: Array<Record<string, unknown>>
): string {
  const icons = catalogRegistryFacade.getIcons();
  const chips: string[] = [];

  if (item.hotbar) {
    chips.push(
      `<span class="chip hotbar" data-tip-title="常驻槽 (Hotbar)" data-tip="开启网关懒加载模式时，常驻槽内的工具仍直接暴露给 Agent，保障最高频调用零延迟。">${icons.star}<span>常驻槽</span></span>`
    );
  }
  if (isLockedEquipment(item)) {
    chips.push(
      `<span class="chip locked" data-tip-title="受保护通道" data-tip="核心通信通道锁定常驻，不可卸载。">${icons.lock}<span>已锁定</span></span>`
    );
  }

  if (item.ownership === 'leased') {
    const l = leases.find(x => x.equipment_id === item.id);
    const leaseId = l ? String(l.id ?? '') : '';
    const ttl = l ? formatTtl(Number(l.ttl_remaining_secs ?? 0)) : '';
    chips.push(
      `<span class="chip leased" data-lease-ttl="${leaseId}" data-tip-title="会话临时租约" data-tip="由 AI Agent 临时挂载使用，倒计时归零自动卸载，不会污染 env.toml 持久配置。">租约 ${ttl}</span>`
    );
  }

  if (item.effects.includes('missing_env')) {
    const missingKey = getMissingEnvVar(item);
    chips.push(
      `<span class="chip warn" data-tip-title="缺少环境变量 ${missingKey}" data-tip="本机尚未向此服务注入必需密钥 ${missingKey}，导致启动握手失败。">${icons.warn}<span>缺 ${missingKey}</span></span>`
    );
    chips.push(
      `<button type="button" class="fix-btn" onclick="event.stopPropagation();quickBindEnv('${item.id}','${missingKey}')" data-tip-title="一键绑定钥匙串" data-tip="已在本机系统钥匙串中识别到 ${missingKey}，点击立即安全关联并恢复握手。">${icons.bolt}<span>绑定修复</span></button>`
    );
  }
  if (item.effects.includes('sealed')) {
    chips.push(
      `<span class="chip danger" data-tip-title="安全封存隔离" data-tip="检测到高危越权参数（如挂载宿主机根目录），已由安全策略自动封存。">已封存</span>`
    );
    chips.push(
      `<button type="button" class="fix-btn" onclick="event.stopPropagation();apiEquipmentCommand('${item.id}',{action:'unseal'})" data-tip-title="净化参数并解封" data-tip="自动移除越权挂载参数并解除安全封存隔离。">${icons.bolt}<span>解封</span></button>`
    );
  }
  if (item.effects.includes('corrupted') || item.effects.includes('drifted')) {
    chips.push(
      `<span class="chip danger" data-tip-title="配置文件漂移损坏" data-tip="磁盘上的宿主文件语法被外部插件改坏，与 env.toml 不一致。">配置漂移</span>`
    );
    chips.push(
      `<button type="button" class="fix-btn" onclick="event.stopPropagation();apiEquipmentCommand('${item.id}',{action:'unseal'})" data-tip-title="按真源覆写修复" data-tip="使用 ~/.plinth/env.toml 的标准定义覆写损坏片段。">${icons.bolt}<span>覆写修复</span></button>`
    );
  }
  if (item.effects.includes('unpinned') && item.ownership !== 'equipped') {
    chips.push(
      `<span class="chip warn" data-tip-title="浮动版本标签 (@latest)" data-tip="未固定版本哈希的远程包，点击启用时将弹出供应链安全确认框。">浮动版本</span>`
    );
  }

  if (chips.length === 0) {
    chips.push(
      `<span style="font-size:11px;color:var(--ink-3);" data-tip-title="${item.ownership === 'equipped' ? '运行正常' : '已停用待命'}" data-tip="${item.ownership === 'equipped' ? '配置与磁盘实态一致，进程健康。' : '保存在停用仓库中，当前不消耗任何上下文 Token。'}">${item.ownership === 'equipped' ? '正常' : '已停用'}</span>`
    );
  }
  return chips.join('');
}

// ============================================================================
// Surface 7: Center Stage Sub-Views
// ============================================================================

function renderRemoteSyncRepoCard(r: RemoteSyncRepo): string {
  const isSynced = r.status === 'synced' || r.status === 'up_to_date';
  const isUnpinned = r.status === 'unpinned' || r.localRef.includes('未锁定');
  const badgeCls = isSynced ? 'ok' : isUnpinned ? 'warn' : 'leased';
  const badgeLabel = isSynced ? '已最新' : isUnpinned ? '建议锁定版本' : '有新版本';

  const itemsHtml = r.items
    .map(
      it => `
                  <div style="background:#07080D;border:1px solid var(--seam);padding:7px 9px;font-size:11.5px;">
                    <div style="display:flex;justify-content:space-between;align-items:center;">
                      <strong style="color:#fff;">${it.name} <span class="chip kind">${it.version}</span></strong>
                      <span style="font-family:var(--font-mono);font-size:10.5px;color:var(--ink-2);">${it.tokens}t · ${it.tools} 工具</span>
                    </div>
                    <div style="color:var(--ink-2);font-size:11px;margin-top:3px;">${it.detail}</div>
                  </div>
                `
    )
    .join('');

  return `
            <div class="ext-slot-card ${isSynced ? 'mounted' : ''}" data-tip-title="${r.repo}" data-tip-meta="${r.provider} · ${r.stars} Stars" data-tip="本地基线 ${r.localRef}，远端最新 ${r.remoteRef}。点击「Dry 预检」可只读拉取完整变更差异。">
              <div style="display:flex;justify-content:space-between;align-items:center;gap:8px;">
                <strong style="font-family:var(--font-mono);font-size:12.5px;">${r.repo}</strong>
                <span class="chip ${badgeCls}">
                  ${badgeLabel}
                </span>
              </div>
              <div class="repo-meta-row">
                <span>本地：${r.localRef}</span>
                <span>→</span>
                <span style="color:#fff;">远端：${r.remoteRef}</span>
              </div>
              <div style="display:flex;flex-direction:column;gap:5px;">
                ${itemsHtml}
              </div>
              <div style="display:flex;gap:6px;margin-top:auto;padding-top:4px;">
                <button type="button" class="btn-tac ghost" style="flex:1;" onclick="fetchRepoReadme('${r.repo}', false)" data-tip-title="阅读完整 README.md" data-tip="拉取并呈现 ${r.repo} 的完整能力说明、工具表与配置示例。">完整 README</button>
                <button type="button" class="btn-tac ghost" style="flex:1;" onclick="inspectPresetRepoDry('${r.id}')" data-tip-title="Dry-Run 差异预检" data-tip="只读拉取 ${r.repo} 的最新 Release 与变更清单，不改动磁盘。">Dry 预检</button>
                <button type="button" class="btn-tac red" style="flex:1;" onclick="quickApplyRepoUpdate('${r.id}')" data-tip-title="安全应用更新" data-tip="更新版本并自动创建不可变快照，随时可 1 秒回档。">安全更新</button>
              </div>
            </div>
          `;
}

function renderRemoteSyncStage(ctx: ViewRenderContext): CenterStageViewPatch {
  const { ui } = ctx;
  const mdToHtml = getMdRenderer(ctx);
  const readmeLibrary = catalogRegistryFacade.getRepoReadmeLibrary();

  let initializedReadmeDoc: Record<string, unknown> | null = null;
  if (!ui.remoteSync.readmeDoc) {
    const defRepo = ui.remoteSync.repos[0]?.repo || 'modelcontextprotocol/servers';
    const defMd =
      readmeLibrary[defRepo] || documentEngineFacade.generateFallbackReadme(defRepo);
    initializedReadmeDoc = {
      repo: defRepo,
      title: `${defRepo} · README.md`,
      markdown: defMd,
      sourceLabel: '本地完整镜像（点击可实时刷新）',
      ghUrl: `https://github.com/${defRepo}`,
      lineCount: defMd.split('\n').length,
    };
  }

  const activeReadmeDoc = (ui.remoteSync.readmeDoc || initializedReadmeDoc) as {
    repo?: string;
    title?: string;
    markdown?: string;
    sourceLabel?: string;
    ghUrl?: string;
    lineCount?: number;
  } | null;

  const readmeMode = ui.remoteSync.readmeViewMode || 'rendered';
  const readmePanelHtml = activeReadmeDoc
    ? `
          <div class="readme-panel">
            <div class="readme-head">
              <div style="display:flex;align-items:center;gap:8px;">
                <span style="font-family:var(--font-mono);font-size:11px;color:var(--red);font-weight:700;">README.md</span>
                <strong style="font-size:13px;color:var(--ink-0);">${esc(activeReadmeDoc.repo || '')}</strong>
                <span class="chip ok">${esc(activeReadmeDoc.sourceLabel || '')} · ${activeReadmeDoc.lineCount ?? 0} 行</span>
              </div>
              <div style="display:flex;align-items:center;gap:6px;">
                <div class="seg-ctrl">
                  <button type="button" class="seg-opt ${readmeMode === 'rendered' ? 'active' : ''}" onclick="setReadmeViewMode('rendered')">渲染视图</button>
                  <button type="button" class="seg-opt ${readmeMode === 'raw' ? 'active' : ''}" onclick="setReadmeViewMode('raw')">原始 Markdown</button>
                </div>
                <button type="button" class="btn-tac ghost" onclick="copyActiveReadme()">复制源码</button>
                <button type="button" class="btn-tac ghost" onclick="openReadmeModal()">全屏阅读</button>
                <button type="button" class="kbd" onclick="ui.remoteSync.readmeDoc=null;renderCenterStage()">收起</button>
              </div>
            </div>
            <div class="readme-body">
              ${
                readmeMode === 'raw'
                  ? `<pre class="code-box" style="margin:0;white-space:pre-wrap;">${esc(activeReadmeDoc.markdown || '')}</pre>`
                  : mdToHtml(activeReadmeDoc.markdown || '')
              }
            </div>
          </div>
        `
    : '';

  const dryPlan = ui.remoteSync.dryPlan as {
    repo?: string;
    source?: string;
    tag?: string;
    stars?: string;
    summary?: string;
    diffLines?: string[];
  } | null;

  const dryPlanHtml = dryPlan
    ? `
          <div class="dry-plan-box">
            <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:8px;">
              <div>
                <strong style="color:var(--ink-0);">Dry-Run 预检结果 · ${esc(dryPlan.repo || '')}</strong>
                <span class="chip ok" style="margin-left:6px;">${esc(dryPlan.tag || 'latest')}</span>
                ${dryPlan.source ? `<span style="font-family:var(--font-mono);font-size:10.5px;color:var(--ink-2);margin-left:6px;">${esc(dryPlan.source)}</span>` : ''}
              </div>
              <div style="display:flex;gap:6px;">
                <button type="button" class="btn-tac red" onclick="applyRemoteDryPlan()">应用到 env.toml（自动建快照）</button>
                <button type="button" class="btn-tac ghost" onclick="ui.remoteSync.dryPlan=null;renderCenterStage()">关闭</button>
              </div>
            </div>
            ${dryPlan.summary ? `<p style="font-size:12px;color:var(--ink-1);margin-bottom:8px;">${esc(dryPlan.summary)}</p>` : ''}
            ${
              Array.isArray(dryPlan.diffLines) && dryPlan.diffLines.length > 0
                ? `<pre class="code-box" style="margin:0;">${esc(dryPlan.diffLines.join('\n'))}</pre>`
                : ''
            }
          </div>
        `
    : '';

  const reposHtml = ui.remoteSync.repos.map(renderRemoteSyncRepoCard).join('');

  const html = `
        <div style="margin-bottom:12px;display:flex;justify-content:space-between;align-items:center;flex-wrap:wrap;gap:8px;">
          <div>
            <h2 style="font-size:16px;font-weight:700;">GitHub 与多源 Dry-Run 读取及安全更新</h2>
            <p style="font-size:12px;color:var(--ink-2);margin-top:2px;">支持直连 GitHub 公开接口实时读取仓库元信息、最新版本与变更摘要；所有操作默认先执行只读预检（Dry-Run），确认后才写入 env.toml 并自动备份快照。</p>
          </div>
          <div style="display:flex;gap:8px;">
            <button type="button" class="btn-tac ghost" onclick="refreshAllRemoteSourcesDry()" data-tip-title="全量源只读预检" data-tip-meta="GET /workbench?refresh=true" data-tip="刷新全部已注册 GitHub 与 Registry 源的缓存状态，不修改任何本地文件。">全部源 Dry 预检</button>
            <button type="button" class="btn-tac ghost" onclick="selectDomain('all')">返回能力矩阵</button>
          </div>
        </div>

        <div class="repo-bar">
          <span style="font-family:var(--font-mono);font-size:11px;color:var(--red);font-weight:700;">GitHub</span>
          <input type="text" class="repo-input" id="gh-repo-input" value="${escAttr(ui.remoteSync.repoInput)}" placeholder="输入任意仓库，例如 modelcontextprotocol/servers 或 https://github.com/owner/repo" oninput="ui.remoteSync.repoInput=this.value" data-tip-title="GitHub 仓库地址" data-tip="支持 owner/repo 简写或完整 GitHub 链接，点击右侧按钮将直接读取该仓库的真实公开元信息与 Release。">
          <button type="button" class="btn-tac ghost" onclick="fetchRepoReadme(ui.remoteSync.repoInput, false)" data-tip-title="读取完整 README.md" data-tip-meta="GET /repos/{owner}/{repo}/readme" data-tip="直连 GitHub 公开接口拉取并渲染该仓库的完整 README.md（离线环境自动展示完整镜像文档），支持源码/渲染视图切换。">阅读完整 README</button>
          <button type="button" class="btn-tac red" onclick="fetchGithubRepoDry()" data-tip-title="Dry-Run 实时读取 GitHub" data-tip-meta="只读查询 · 零磁盘修改" data-tip="调用 GitHub 公开只读接口获取最新星标、默认分支、最新 Release Tag 与更新摘要，并生成可审阅的变更预检单。">${ui.remoteSync.loading ? '读取中...' : 'Dry 读取仓库信息'}</button>
        </div>

        ${readmePanelHtml}

        ${dryPlanHtml}

        <div class="ext-panel-grid">
          ${reposHtml}
        </div>
      `;

  return {
    html,
    counterText: null,
    initializedReadmeDoc,
    clearAnimateRows: false,
  };
}

function renderSettingsStage(ctx: ViewRenderContext): CenterStageViewPatch {
  const { ui } = ctx;
  const presets = catalogRegistryFacade.getStylePresets();
  const curStyle = presets.find(s => s.id === ui.theme) || presets[0];

  const darkCount = presets.filter(s => s.polarity === 'dark').length;
  const lightCount = presets.filter(s => s.polarity === 'light').length;
  const filteredStyles =
    ui.styleFilter === 'all'
      ? presets
      : presets.filter(s => s.polarity === ui.styleFilter);

  const cardsHtml = filteredStyles
    .map((s, idx) => {
      const isActive = s.id === ui.theme;
      const isLight = s.polarity === 'light';
      const ink = isLight ? '#16181D' : '#F1F3F8';
      const polarityFull = isLight ? '浅色明场' : '深色暗场';
      const badgeHtml = isActive
        ? '<span class="chip ok">使用中</span>'
        : `<span class="chip kind">${isLight ? '浅色' : '深色'}</span>`;
      const swatchDotsHtml = s.swatches
        .map(
          sw =>
            `<span class="swatch-dot" style="background:${sw};border-radius:${s.radius};"></span>`
        )
        .join('');

      return `
                  <button type="button" class="style-card ${isActive ? 'active' : ''}" style="animation-delay:${idx * 24}ms;" onclick="setTheme('${s.id}', this)" data-tip-title="${s.code} · ${s.name}" data-tip-meta="${polarityFull} · ${s.geometry}" data-tip="${s.desc} 点击立即应用整套色彩、材质、倒角几何与背景纹理。">
                    <div class="style-mini-stage" style="background:${s.swatches[0]};border-radius:${s.radius};">
                      <div class="mini-top" style="background:${s.swatches[1]};border-radius:${s.radius};">
                        <div class="mini-dots"><span style="background:${s.swatches[2]};"></span><span style="background:${ink};opacity:0.4;"></span></div>
                        <span style="width:18px;height:4px;background:${s.swatches[2]};display:block;"></span>
                      </div>
                      <div class="mini-body">
                        <div class="mini-rail" style="background:${s.swatches[1]};border-radius:${s.radius};">
                          <span style="height:6px;background:${s.swatches[2]};display:block;"></span>
                          <span style="height:5px;background:${ink};opacity:0.22;display:block;"></span>
                          <span style="height:5px;background:${ink};opacity:0.22;display:block;"></span>
                        </div>
                        <div class="mini-side" style="background:${s.swatches[1]};border-radius:${s.radius};">
                          <span class="mini-row accent" style="background:${s.swatches[2]};"></span>
                          <span class="mini-row" style="background:${ink};opacity:0.25;"></span>
                          <span class="mini-row" style="background:${ink};opacity:0.18;"></span>
                        </div>
                        <div class="mini-main" style="background:${s.swatches[1]};border-radius:${s.radius};">
                          <span class="mini-row accent" style="background:${s.swatches[2]};width:72%;"></span>
                          <span class="mini-row" style="background:${s.swatches[3]};width:88%;"></span>
                          <span class="mini-row" style="background:${ink};opacity:0.28;width:64%;"></span>
                        </div>
                      </div>
                    </div>

                    <div class="style-card-meta">
                      <div>
                        <div class="style-card-name"><span style="font-family:var(--font-mono);color:var(--red);margin-right:5px;font-size:11px;">${s.code}</span>${s.name}</div>
                        <div class="style-card-sub">${s.en}</div>
                      </div>
                      ${badgeHtml}
                    </div>

                    <div class="style-card-desc">${s.desc}</div>

                    <div class="style-swatch-row">
                      <div class="swatch-dots">
                        ${swatchDotsHtml}
                      </div>
                      <span style="font-family:var(--font-mono);font-size:10px;color:var(--ink-2);">${s.geometry}</span>
                    </div>
                  </button>
                `;
    })
    .join('');

  const html = `
        <div class="settings-shell">
          <div class="settings-hero">
            <div>
              <h2>系统设置与视觉风格工坊</h2>
              <p>当前生效风格：<strong style="color:var(--red);">${curStyle.code} · ${curStyle.name}</strong>（${curStyle.en} · ${curStyle.geometry}）</p>
            </div>
            <div style="display:flex;gap:8px;align-items:center;">
              <button type="button" class="btn-tac ghost" onclick="resetSettingsDefaults()" data-tip-title="恢复出厂默认设置" data-tip="将风格恢复为巴比伦绯碳，并重置所有动效与密度偏好。">恢复默认</button>
              <button type="button" class="btn-tac red" onclick="selectDomain('all')" data-tip-title="返回主能力矩阵" data-tip="退出设置子界面，回到多宿主能力控制矩阵。">返回能力矩阵</button>
            </div>
          </div>

          <section>
            <div class="settings-sec-head">
              <div class="settings-sec-title"><em>01</em><span>视觉风格工坊 · ${presets.length} 种独立美学体系</span></div>
              <div class="seg-ctrl" data-tip-title="按明暗极性筛选风格" data-tip="在全部 ${presets.length} 套风格、${darkCount} 套深色暗场风格与 ${lightCount} 套浅色明场风格之间快速筛选。">
                <button type="button" class="seg-opt ${ui.styleFilter === 'all' ? 'active' : ''}" onclick="setStyleFilter('all')">全部 ${presets.length}</button>
                <button type="button" class="seg-opt ${ui.styleFilter === 'dark' ? 'active' : ''}" onclick="setStyleFilter('dark')">深色暗场 ${darkCount}</button>
                <button type="button" class="seg-opt ${ui.styleFilter === 'light' ? 'active' : ''}" onclick="setStyleFilter('light')">浅色明场 ${lightCount}</button>
              </div>
            </div>

            <div class="style-gallery-grid">
              ${cardsHtml}
            </div>
          </section>

          <section>
            <div class="settings-sec-head">
              <div class="settings-sec-title"><em>02</em><span>动态引擎与交互质感偏好</span></div>
            </div>
            <div class="pref-grid">
              <div class="pref-row" data-tip-title="精密机械微声效" data-tip="开启或静音浏览器本地 Web Audio 合成的微动开关、光纤锁定与同步提示音。">
                <div class="pref-info"><strong>精密机械微声效</strong><span>操作八角插槽、开关与同步时的克制触觉反馈</span></div>
                <button type="button" class="mech-toggle ${ui.soundOn ? 'on' : ''}" onclick="toggleSoundFx();renderCenterStage();"></button>
              </div>
              <div class="pref-row" data-tip-title="声学材质方案" data-tip="在巴比伦玻璃钛金谐波、紧致机械键盘轴体、深空低频合成三种听觉手感间实时切换。">
                <div class="pref-info"><strong>微声学材质方案</strong><span>实时切换点击与连击升调的合成音色</span></div>
                <div class="seg-ctrl">
                  <button type="button" class="seg-opt ${ui.audioProfile === 'babylonia' ? 'active' : ''}" onclick="setAudioProfile('babylonia')">巴比伦</button>
                  <button type="button" class="seg-opt ${ui.audioProfile === 'mechanical' ? 'active' : ''}" onclick="setAudioProfile('mechanical')">机械轴</button>
                  <button type="button" class="seg-opt ${ui.audioProfile === 'synth' ? 'active' : ''}" onclick="setAudioProfile('synth')">深空合成</button>
                </div>
              </div>
              <div class="pref-row" data-tip-title="因果光纤信号总线" data-tip="开关点击宿主插槽、模块启停和自检闭环时的 SVG 正交光纤脉冲轨迹。">
                <div class="pref-info"><strong>因果光纤信号总线</strong><span>操作时向目标宿主节点或同步核心发射脉冲流</span></div>
                <button type="button" class="mech-toggle ${ui.signalBusOn ? 'on' : ''}" onclick="togglePrefFlag('signalBusOn')"></button>
              </div>
              <div class="pref-row" data-tip-title="战术打击感与粒子连击" data-tip="开启类似动作游戏的连击链、几何微火花粒子、Token 浮动数字与机械后坐力反馈（静止时 0% CPU 占用）。">
                <div class="pref-info"><strong>战术打击感与粒子连击</strong><span>点击火花、连击升调、Token 浮字与机械后坐力</span></div>
                <button type="button" class="mech-toggle ${ui.juiceOn ? 'on' : ''}" onclick="togglePrefFlag('juiceOn')"></button>
              </div>
              <div class="pref-row" data-tip-title="动效强度档位" data-tip="按个人偏好或省电需求调节动画速率与幅值。">
                <div class="pref-info"><strong>全局动效强度</strong><span>调节扫描线、准星与弹性过渡速率</span></div>
                <div class="seg-ctrl">
                  <button type="button" class="seg-opt ${ui.motionLevel === 'full' ? 'active' : ''}" onclick="setPrefValue('motionLevel','full')">完整</button>
                  <button type="button" class="seg-opt ${ui.motionLevel === 'calm' ? 'active' : ''}" onclick="setPrefValue('motionLevel','calm')">克制</button>
                  <button type="button" class="seg-opt ${ui.motionLevel === 'reduced' ? 'active' : ''}" onclick="setPrefValue('motionLevel','reduced')">极简</button>
                </div>
              </div>
              <div class="pref-row" data-tip-title="矩阵行高密度" data-tip="在舒展的 48px 航电行距与高频 38px 紧凑行距之间一键切换。">
                <div class="pref-info"><strong>矩阵信息密度</strong><span>控制主表格每行留白与垂直呼吸感</span></div>
                <div class="seg-ctrl">
                  <button type="button" class="seg-opt ${ui.density === 'aerospace' ? 'active' : ''}" onclick="setPrefValue('density','aerospace')">舒展</button>
                  <button type="button" class="seg-opt ${ui.density === 'compact' ? 'active' : ''}" onclick="setPrefValue('density','compact')">紧凑</button>
                </div>
              </div>
              <div class="pref-row" data-tip-title="全局悬浮注释级别" data-tip="控制鼠标悬停在界面元素上时，是展示完整两层白话详注还是关闭。">
                <div class="pref-info"><strong>全局悬浮注释</strong><span>鼠标划过任意按钮与指标时的双层白话说明</span></div>
                <div class="seg-ctrl">
                  <button type="button" class="seg-opt ${ui.tooltipMode === 'rich' ? 'active' : ''}" onclick="setPrefValue('tooltipMode','rich')">双层详注</button>
                  <button type="button" class="seg-opt ${ui.tooltipMode === 'off' ? 'active' : ''}" onclick="setPrefValue('tooltipMode','off')">关闭</button>
                </div>
              </div>
              <div class="pref-row" data-tip-title="写入前自动快照护栏" data-tip="确保每次 Apply 写入宿主磁盘前都会生成不可变 CAS 快照，随时 1 秒无损还原。">
                <div class="pref-info"><strong>自动快照安全网</strong><span>Apply 写入前强制生成不可变快照备份</span></div>
                <button type="button" class="mech-toggle ${ui.autoSnapshot ? 'on' : ''}" onclick="togglePrefFlag('autoSnapshot')"></button>
              </div>
            </div>
          </section>

          <section>
            <div class="settings-sec-head">
              <div class="settings-sec-title"><em>03</em><span>控制面运行时与配置导入导出</span></div>
            </div>
            <div class="pref-grid">
              <div class="pref-row">
                <div class="pref-info"><strong>本机控制面守护端点</strong><span style="font-family:var(--font-mono);">http://127.0.0.1:4242 · API v1 + WS</span></div>
                <span class="chip ok">已锁定回环</span>
              </div>
              <div class="pref-row">
                <div class="pref-info"><strong>导出界面偏好快照</strong><span>复制当前风格与交互偏好 JSON 至剪贴板</span></div>
                <button type="button" class="btn-tac ghost" onclick="exportSettingsJson()">复制配置 JSON</button>
              </div>
            </div>
          </section>
        </div>
      `;

  return {
    html,
    counterText: null,
    initializedReadmeDoc: null,
    clearAnimateRows: false,
  };
}

function renderPoliciesStage(ctx: ViewRenderContext): CenterStageViewPatch {
  const { workbench } = ctx;
  const icons = catalogRegistryFacade.getIcons();
  const isPropose = workbench.agent_api.mode !== 'direct_apply';
  const ttlMin = Math.round((workbench.gateway.default_lease_ttl_secs || 1800) / 60);
  const protectedMcps =
    workbench.agent_api.protected_mcps && workbench.agent_api.protected_mcps.length > 0
      ? workbench.agent_api.protected_mcps
      : ['plinth'];

  const protectedChipsHtml = protectedMcps
    .map(name => `<span class="chip hotbar">${name}</span>`)
    .join('');

  const html = `
        <div style="margin-bottom:14px;display:flex;justify-content:space-between;align-items:center;">
          <div>
            <h2 style="font-size:16px;font-weight:700;">人机协同策略与配额</h2>
            <p style="font-size:12px;color:var(--ink-2);margin-top:2px;">统一管控 Agent 对本机环境的修改权限、临时租约生命周期与启动预算红线。</p>
          </div>
          <button type="button" class="btn-tac ghost" onclick="selectDomain('all')">返回能力矩阵</button>
        </div>
        <div class="ext-panel-grid">
          <div class="ext-slot-card mounted" data-tip-title="Agent 写入权限模式" data-tip="决定 AI 代理请求挂载新工具时，是必须经过你点击批准（审批制），还是允许直接写入配置（直通制）。">
            <div style="display:flex;justify-content:space-between;align-items:center;">
              <strong>Agent 变更权限模式</strong>
              <span class="chip ${isPropose ? 'ok' : 'warn'}">${isPropose ? '审批制（推荐）' : '直通制（高权限）'}</span>
            </div>
            <p style="font-size:12px;color:var(--ink-2);">${
              isPropose
                ? '当前策略：AI 发起的变更会进入顶部提案横幅，经你确认后才写入 env.toml。'
                : '当前策略：AI 发起的变更将自动直接写入 env.toml（仍保留自动快照）。'
            }</p>
            <div style="display:flex;gap:8px;">
              <button type="button" class="btn-tac ${isPropose ? 'red' : 'ghost'}" onclick="setAgentPolicyMode('propose_only')">审批制 (propose_only)</button>
              <button type="button" class="btn-tac ${isPropose ? 'ghost' : 'red'}" onclick="setAgentPolicyMode('direct_apply')">直通制 (direct_apply)</button>
            </div>
          </div>

          <div class="ext-slot-card mounted" data-tip-title="临时租约默认有效期" data-tip="调整 POST /api/v1/gateway 的 default_lease_ttl_secs，控制 Agent 临时挂载工具的自动过期时间。">
            <div style="display:flex;justify-content:space-between;align-items:center;">
              <strong>会话租约默认有效期 (TTL)</strong>
              <span style="font-family:var(--font-mono);color:var(--cyan);font-weight:700;">${ttlMin} 分钟</span>
            </div>
            <p style="font-size:12px;color:var(--ink-2);">超时后自动卸载临时工具，确保不污染持久配置文件。</p>
            <input type="range" class="range-input" min="5" max="120" step="5" value="${ttlMin}" onchange="updateLeaseTtl(this.value)">
            <div style="display:flex;justify-content:space-between;font-family:var(--font-mono);font-size:10px;color:var(--ink-3);">
              <span>5 分钟</span><span>30 分钟（默认）</span><span>120 分钟</span>
            </div>
          </div>

          <div class="ext-slot-card mounted" data-tip-title="核心受保护列表" data-tip="列表中的 MCP 服务在界面与 API 层均被锁定，防止误卸载导致控制面失联。">
            <div style="display:flex;justify-content:space-between;align-items:center;">
              <strong>受保护锁定通道</strong>
              <span class="chip locked">${icons.lock} ${protectedMcps.length} 项</span>
            </div>
            <p style="font-size:12px;color:var(--ink-2);">以下服务受后端 403 LOCKED_EQUIPMENT 保护，任何 Agent 或误操作均无法停用：</p>
            <div class="tag-row">
              ${protectedChipsHtml}
            </div>
          </div>
        </div>
      `;

  return {
    html,
    counterText: null,
    initializedReadmeDoc: null,
    clearAnimateRows: false,
  };
}

function renderExtensionsStage(ctx: ViewRenderContext): CenterStageViewPatch {
  const { ui, extensionRegistry } = ctx;

  const cardsHtml = extensionRegistry.slots
    .map(s => {
      const isReserved = s.status === 'reserved';
      const cardCls = isReserved ? 'reserved' : s.enabled ? 'mounted' : '';
      const chipCls = isReserved ? 'kind' : s.enabled ? 'ok' : 'locked';
      const chipText = isReserved ? '预留接口' : s.enabled ? '已挂载运行' : '待挂载';
      const actionHtml = isReserved
        ? `<span style="font-size:11px;color:var(--ink-3);">遵循 EXTENSION_REGISTRY 标准接口，后续开发可直接注册挂载</span>`
        : s.enabled
          ? `<button type="button" class="btn-tac ghost" onclick="toggleExtension('${s.id}')">卸载此扩展</button>`
          : `<button type="button" class="btn-tac red" onclick="toggleExtension('${s.id}')">动态挂载到工作台</button>`;

      return `
            <div class="ext-slot-card ${cardCls}" data-tip-title="${s.name}" data-tip-meta="${s.mountPoint}" data-tip="${s.desc}">
              <div style="display:flex;justify-content:space-between;align-items:center;gap:8px;">
                <strong>${s.name}</strong>
                <span class="chip ${chipCls}">
                  ${chipText}
                </span>
              </div>
              <div style="font-family:var(--font-mono);font-size:10.5px;color:var(--ink-2);">挂载点：${s.mountPoint}</div>
              <p style="font-size:12px;color:var(--ink-1);">${s.desc}</p>
              <div style="margin-top:auto;padding-top:6px;">
                ${actionHtml}
              </div>
            </div>
          `;
    })
    .join('');

  const html = `
        <div style="margin-bottom:14px;display:flex;justify-content:space-between;align-items:center;flex-wrap:wrap;gap:10px;">
          <div>
            <h2 style="font-size:16px;font-weight:700;">可扩展架构与插件插槽中心</h2>
            <p style="font-size:12px;color:var(--ink-2);margin-top:2px;">界面采用「核心框架 + 四类标准插槽」解耦设计，可在不破坏现有布局的前提下持续挂入新能力与新主题。</p>
          </div>
          <div style="display:flex;gap:8px;">
            <button type="button" class="btn-tac ${ui.theme === 'crimson-carbon' ? 'red' : 'ghost'}" onclick="setTheme('crimson-carbon')" data-tip-title="猩红黑钛主题" data-tip="默认战双黑红冷钛配色方案。">猩红黑钛</button>
            <button type="button" class="btn-tac ${ui.theme === 'titanium-ice' ? 'red' : 'ghost'}" onclick="setTheme('titanium-ice')" data-tip-title="冰蓝钛合金主题" data-tip="通过 CSS 变量插槽即时切换为冷峻冰蓝战术配色，演示主题扩展能力。">冰蓝钛合金</button>
          </div>
        </div>

        <div class="ext-panel-grid">
          ${cardsHtml}
        </div>
      `;

  return {
    html,
    counterText: null,
    initializedReadmeDoc: null,
    clearAnimateRows: false,
  };
}

function renderEmptyBareStage(ctx: ViewRenderContext): CenterStageViewPatch {
  const { ui } = ctx;

  const actionsHtml = ui.coldStartPreview
    ? `
            <div style="background:#07080D;border:1px solid var(--seam);padding:12px;font-family:var(--font-mono);font-size:11.5px;display:flex;flex-direction:column;gap:4px;">
              <div class="diff-add">+ 导入 ~/.claude.json → 7 个 MCP + 6 个 Skill</div>
              <div class="diff-add">+ 导入 ~/.codex/config.toml → 对齐公共声明源</div>
              <div style="color:var(--ink-2);">* 自动生成不可变备份快照 gen-001，零丢失风险</div>
            </div>
            <div style="display:flex;gap:10px;flex-wrap:wrap;">
              <button type="button" class="btn-tac red" style="padding:10px 18px;" onclick="loadScenario('healthy_daily')">确认导入并接管本机配置</button>
              <button type="button" class="btn-tac ghost" style="padding:10px 16px;" onclick="ui.coldStartPreview=false;renderCenterStage()">取消预览</button>
            </div>
          `
    : `
            <div style="display:flex;gap:10px;flex-wrap:wrap;">
              <button type="button" class="btn-tac red" style="padding:10px 18px;" onclick="ui.coldStartPreview=true;renderCenterStage()">一键导入本机宿主配置（先预览差异）</button>
              <button type="button" class="btn-tac ghost" style="padding:10px 16px;" onclick="loadScenario('healthy_daily');handleApplySet('lean-daily')">使用极简日常模板（lean-daily）</button>
            </div>
          `;

  const html = `
        <div class="empty-scaffold">
          <div style="color:var(--red);font-weight:700;font-size:11.5px;">冷启动引导 · 当前尚未接管任何能力</div>
          <h2 style="font-size:20px;font-weight:700;">检测到本机散落配置，可一键无损接管</h2>
          <p style="color:var(--ink-1);font-size:12.5px;">已扫描到 <code style="font-family:var(--font-mono);color:#fff;">~/.claude.json</code> 与 <code style="font-family:var(--font-mono);color:#fff;">~/.codex/config.toml</code>。接管前自动建立不可变备份快照 <strong>gen-001</strong>，随时可 1 秒回档。</p>
          ${actionsHtml}
        </div>
      `;

  return {
    html,
    counterText: null,
    initializedReadmeDoc: null,
    clearAnimateRows: false,
  };
}

function renderChassisStage(): CenterStageViewPatch {
  const icons = catalogRegistryFacade.getIcons();
  const guards = [
    {
      name: 'hashline-edit-guard',
      desc: '写入前校验行级内容哈希锚点，防止基于陈旧上下文误改代码（0 Token 开销）。',
    },
    {
      name: 'env-secret-redactor',
      desc: '拦截明文密钥写入宿主 JSON/TOML 配置文件，强制走系统钥匙串引用。',
    },
  ];

  const html = `<div class="card-grid">${guards
    .map(
      g => `
        <article class="tac-card" data-tip-title="${g.name}" data-tip-meta="内核级守卫" data-tip="${g.desc}">
          <div style="display:flex;justify-content:space-between;"><strong>${g.name}</strong><span class="chip locked">${icons.lock} 已锁定</span></div>
          <p style="color:var(--ink-2);font-size:12px;">${g.desc}</p>
        </article>
      `
    )
    .join('')}</div>`;

  return {
    html,
    counterText: null,
    initializedReadmeDoc: null,
    clearAnimateRows: false,
  };
}

function renderMatrixRow(
  item: EquipmentRecord,
  index: number,
  ctx: ViewRenderContext,
  harnesses: HarnessMeta[]
): string {
  const { ui, workbench } = ctx;
  const icons = catalogRegistryFacade.getIcons();
  const maxTokens = workbench.weight.max_tokens || 12000;
  const leases = getLeases(workbench);

  const isOn = item.ownership === 'equipped' || item.ownership === 'leased';
  const rowCls: string[] = [];
  if (ui.selectedEquipmentId === item.id) rowCls.push('selected-row');
  if (index === ui.cursorIdx) rowCls.push('cursor-row');
  if (!isOn) rowCls.push('stashed-row');
  if (hasEquipmentIssue(item)) rowCls.push('issue-row');
  else if (item.ownership === 'leased') rowCls.push('leased-row');
  else if (item.hotbar) rowCls.push('hotbar-row');

  const serial = `${item.kind === 'mcp' ? 'M' : 'S'}-${String(index + 1).padStart(2, '0')}`;
  const staggerMs = Math.min(index, 14) * 18;
  const checked = ui.multiSelected.has(item.id);
  const kindLabel = item.kind === 'mcp' ? 'MCP' : 'Skill';
  const sourceName = String(item.source_name ?? item.source ?? '内置核心库');
  const tokens = item.weight.tokens;
  const tools = item.weight.tools;

  const socketsHtml = harnesses
    .map(h => {
      const projected = isOn && (item.harnesses || []).includes(h.harness);
      const sCls = ['host-socket'];
      if (projected) {
        sCls.push('projected');
        if (item.ownership === 'leased') sCls.push('leased');
        if (isHarnessDrifted(workbench, ui.outOfSyncPaths, h.harness, h.path)) sCls.push('drifted');
      }
      if (ui.lastPulsedSocket === `${item.id}:${h.harness}`) {
        sCls.push('pulsed');
      }
      const tipMeta = projected ? '已挂载' : '未挂载';
      const tipBody = projected
        ? `当前已投射至 ${h.name} (${h.path})。点击可单独取消该宿主的挂载，不影响其他宿主。`
        : `当前未投射至 ${h.name}。点击立即将其加入 ${h.path} 的期望配置。`;
      return `<td style="text-align:center;" data-col-harness="${h.harness}" onclick="event.stopPropagation()">
                      <button type="button" class="${sCls.join(' ')}" onclick="handleToggleEquipmentHarness('${item.id}', '${h.harness}', this)" data-tip-title="${item.name} → ${h.name}" data-tip-meta="${tipMeta}" data-tip="${tipBody}">${projected ? icons.socketOn : icons.socketOff}</button>
                    </td>`;
    })
    .join('');

  const tokBarPct = Math.min(100, Math.round((tokens / 500) * 100));
  const tokShare = ((tokens / maxTokens) * 100).toFixed(1);
  const tokFillCls = tokens >= 400 ? 'heavy' : '';

  const chipsHtml = renderStatusChips(
    item,
    leases as unknown as Array<Record<string, unknown>>
  );

  const locked = isLockedEquipment(item);
  const toggleCls = buildToggleClass(item);
  const toggleTipTitle = locked
    ? '受保护锁定项'
    : !isOn
      ? `启用 ${item.name}`
      : `停用 ${item.name}`;
  const toggleTipBody = locked
    ? '核心内省通道已锁定常驻，确保 Agent 租约与控制面通信不断连。'
    : !isOn
      ? '点击重新启用并加入待同步投影队列。'
      : `点击移入停用仓库，立即释放 ${tokens}t 启动预算。`;

  return `
                <tr class="${rowCls.join(' ')} ${ui.animateRows && index < 16 ? 'row-enter' : ''}" data-row-serial="${serial}" data-row-name="${escAttr(item.name)}" style="--stagger:${staggerMs}ms;" onclick="ui.cursorIdx=${index};selectEquipment('${escAttr(item.id)}')">
                  <td onclick="event.stopPropagation()">
                    <button type="button" class="check-sq ${checked ? 'checked' : ''}" onclick="toggleMultiSelect(event, '${escAttr(item.id)}')" data-tip-title="多选 ${escAttr(item.name)}" data-tip-meta="快捷键 Space" data-tip="勾选后可与其他能力项一起执行批量启用、批量停用或切换常驻槽。">${checked ? icons.check : ''}</button>
                  </td>
                  <td data-tip-title="${escAttr(item.name)}" data-tip-meta="${sourceName} · ${tools} 工具" data-tip="${escAttr(item.summary)} 点击此行在右侧抽屉查看启动命令、环境变量与原始 TOML。">
                    <div style="display:flex;align-items:center;gap:8px;">
                      <span class="mod-serial">${serial}</span>
                      <strong style="color:#fff;font-size:12.5px;">${item.name}</strong>
                      <span class="chip kind">${kindLabel}</span>
                    </div>
                  </td>
                  ${socketsHtml}
                  <td data-tip-title="上下文占用 · ${tokens} tokens" data-tip-meta="占总上限 ${tokShare}%" data-tip="此能力在宿主启动时暴露 ${tools} 个工具定义，约消耗 ${tokens} tokens 启动上下文。">
                    <div class="tok-cell">
                      <span style="font-family:var(--font-mono);color:var(--ink-1);font-size:11px;">${tokens}t</span>
                      <div class="tok-track"><div class="tok-fill ${tokFillCls}" style="width:${tokBarPct}%;"></div></div>
                    </div>
                  </td>
                  <td><div class="tag-row">${chipsHtml}</div></td>
                  <td style="text-align:right;" onclick="event.stopPropagation()">
                    <button type="button" class="${toggleCls}" onclick="handleToggleEquip(event, '${item.id}')" data-tip-title="${toggleTipTitle}" data-tip-meta="快捷键 e" data-tip="${toggleTipBody}"></button>
                  </td>
                </tr>
              `;
}

function renderMatrixStage(ctx: ViewRenderContext): CenterStageViewPatch {
  const { workbench, filteredEquipment } = ctx;
  const harnesses = catalogRegistryFacade.getHarnessMeta();

  const harnessHeadersHtml = harnesses
    .map(
      h =>
        `<th style="text-align:center;width:48px;" data-col-harness="${h.harness}" data-tip-title="${h.name}" data-tip-meta="${h.path}" data-tip="直接点击此列中的八角光学插槽，单独开关该能力在 ${h.name} 中的投影。">${h.short}</th>`
    )
    .join('');

  const rowsHtml = filteredEquipment
    .map((item, idx) => renderMatrixRow(item, idx, ctx, harnesses))
    .join('');

  const html = `
        <table class="opt-matrix">
          <thead>
            <tr>
              <th style="width:32px;" data-tip-title="批量勾选列" data-tip="勾选多项后，底部将浮出批量操作条。"></th>
              <th data-tip-title="能力模块" data-tip="本机纳管的 MCP 服务与 Skill 工作流。点击任意一行在右侧展开底层详情。">能力模块</th>
              ${harnessHeadersHtml}
              <th style="width:86px;" data-tip-title="启动上下文开销" data-tip="该能力挂载后在宿主启动时消耗的上下文 Token 数量与占比刻度。">上下文开销</th>
              <th data-tip-title="运行状态与行内修复" data-tip="展示常驻槽、锁定、租约或告警状态；遇到异常可直接点击旁边的修复按钮。">状态与修复</th>
              <th style="text-align:right;width:68px;" data-tip-title="总开关" data-tip="控制该能力是否启用（快捷键 e）。关闭后会立即释放启动预算。">开关</th>
            </tr>
          </thead>
          <tbody>
            ${rowsHtml}
          </tbody>
        </table>
      `;

  return {
    html,
    counterText: `${filteredEquipment.length} / ${workbench.equipment.length} 项`,
    initializedReadmeDoc: null,
    clearAnimateRows: true,
  };
}

function renderCardsStage(ctx: ViewRenderContext): CenterStageViewPatch {
  const { ui, workbench, filteredEquipment } = ctx;
  const harnesses = catalogRegistryFacade.getHarnessMeta();
  const icons = catalogRegistryFacade.getIcons();
  const leases = getLeases(workbench);

  const cardsHtml = filteredEquipment
    .map((item, idx) => {
      const isSelected = ui.selectedEquipmentId === item.id;
      const isStashed = item.ownership === 'stashed';
      const kindLabel = item.kind === 'mcp' ? 'MCP' : 'Skill';
      const toggleCls = buildToggleClass(item);
      const tokens = item.weight.tokens;
      const tools = item.weight.tools;
      const chipsHtml = renderStatusChips(
        item,
        leases as unknown as Array<Record<string, unknown>>
      );

      const socketsHtml = harnesses
        .map(h => {
          const projected = !isStashed && (item.harnesses || []).includes(h.harness);
          return `<button type="button" class="host-socket ${projected ? 'projected' : ''}" style="width:22px;height:20px;" onclick="handleToggleEquipmentHarness('${item.id}', '${h.harness}')" data-tip-title="${item.name} → ${h.name}" data-tip="点击切换此能力在 ${h.path} 的投影状态。">${projected ? icons.socketOn : icons.socketOff}</button>`;
        })
        .join('');

      return `
          <article class="tac-card ${isSelected ? 'selected' : ''} ${isStashed ? 'stashed' : ''}" onclick="ui.cursorIdx=${idx};selectEquipment('${item.id}')" data-tip-title="${item.name}" data-tip-meta="${tokens}t · ${tools} 工具" data-tip="${item.summary} 点击卡片在右侧展开底层详情。">
            <div style="display:flex;justify-content:space-between;align-items:center;">
              <div style="display:flex;align-items:center;gap:7px;">
                <strong style="color:#fff;">${item.name}</strong>
                <span class="chip kind">${kindLabel}</span>
              </div>
              <button type="button" class="${toggleCls}" onclick="handleToggleEquip(event, '${item.id}')"></button>
            </div>
            <p style="font-size:11.5px;color:var(--ink-2);white-space:nowrap;overflow:hidden;text-overflow:ellipsis;">${item.summary}</p>
            <div class="tag-row">${chipsHtml}</div>
            <div style="display:flex;justify-content:space-between;align-items:center;padding-top:8px;border-top:1px solid rgba(255,255,255,0.05);">
              <div style="display:flex;gap:4px;" onclick="event.stopPropagation()">
                ${socketsHtml}
              </div>
              <span style="font-family:var(--font-mono);font-size:11px;color:var(--ink-2);">${tokens}t</span>
            </div>
          </article>
        `;
    })
    .join('');

  return {
    html: `<div class="card-grid">${cardsHtml}</div>`,
    counterText: `${filteredEquipment.length} / ${workbench.equipment.length} 项`,
    initializedReadmeDoc: null,
    clearAnimateRows: true,
  };
}

function shortenHomePath(p: string): string {
  return p.replace(/^\/home\/[^/]+/, '~').replace(/^\/Users\/[^/]+/, '~');
}

function renderWorkspacesStage(ctx: ViewRenderContext): CenterStageViewPatch {
  const wsState = ctx.workspacesState;
  const workspaces = wsState?.workspaces || [];
  const profiles = wsState?.available_profiles || ['default'];
  const selectedId = ctx.selectedWorkspaceId || null;
  const activeFilter = ctx.workspaceFilter || 'all';
  const searchRaw = ctx.workspaceSearch || '';
  const searchLower = searchRaw.trim().toLowerCase();
  const checkedSet = ctx.workspaceSelectedIds || new Set<string>();
  const addOpen = !!ctx.workspaceAddOpen;

  const regCount = workspaces.filter(w => w.registered).length;
  const mattCount = workspaces.filter(w => w.matt?.configured).length;
  const aociCount = workspaces.filter(w => w.aoci.initialized).length;
  const hookCount = workspaces.filter(w => w.hooks.hooks_path_active).length;
  const missingCount = workspaces.filter(w => w.missing_items.length > 0).length;

  const filtered = workspaces.filter(w => {
    if (activeFilter === 'registered' && !w.registered) return false;
    if (activeFilter === 'missing' && w.missing_items.length === 0) return false;
    if (activeFilter === 'matt' && !w.matt?.configured) return false;
    if (activeFilter === 'aoci' && !w.aoci.initialized) return false;
    if (activeFilter === 'hooks' && !w.hooks.hooks_path_active) return false;
    if (searchLower) {
      const hay = `${w.name} ${w.path} ${w.git.branch || ''} ${w.git.remote_repo || ''} ${w.profile}`.toLowerCase();
      if (!hay.includes(searchLower)) return false;
    }
    return true;
  });

  const pstack = wsState?.pstack_global;
  const pstackBtnHtml = pstack
    ? pstack.synced
      ? `<span class="ws-chip ok" title="~/.agents · ~/.claude/rules · ~/.cursor/rules 三宿主已对齐"><span class="ws-chip-dot"></span>pstack 3/3 已同步</span>`
      : `<button type="button" class="ws-btn amber" onclick="apiSyncPstackGlobal()" title="把 ~/.agents/pstack-models.md 一键同步到 Claude Code 与 Cursor 全局规则">同步 pstack (${[pstack.agents_file, pstack.claude_file, pstack.cursor_file].filter(Boolean).length}/3)</button>`
    : '';

  const filterTabs = [
    { id: 'all', label: `全部 ${workspaces.length}` },
    { id: 'registered', label: `已纳管 ${regCount}` },
    { id: 'missing', label: `待补齐 ${missingCount}` },
    { id: 'matt', label: `Matt ${mattCount}` },
    { id: 'aoci', label: `AOCI ${aociCount}` },
    { id: 'hooks', label: `护栏 ${hookCount}` },
  ]
    .map(
      t =>
        `<button type="button" class="ws-tab ${activeFilter === t.id ? 'active' : ''}" onclick="setWorkspaceFilter('${t.id}')">${escHtml(t.label)}</button>`
    )
    .join('');

  const batchBarHtml =
    checkedSet.size > 0
      ? `
        <div class="ws-batch-bar">
          <div>已选中 <strong>${checkedSet.size}</strong> 个仓库</div>
          <div style="display:flex;gap:6px;flex-wrap:wrap;">
            <button type="button" class="ws-btn" onclick="apiBatchWorkspaces('register')">批量纳管</button>
            <button type="button" class="ws-btn amber" onclick="apiBatchWorkspaces('matt')">批量配 Matt</button>
            <button type="button" class="ws-btn emerald" onclick="apiBatchWorkspaces('bootstrap')">批量一键全配</button>
            <button type="button" class="ws-btn" onclick="clearWorkspaceSelection()">取消勾选</button>
          </div>
        </div>
      `
      : '';

  const addDrawerHtml = addOpen
    ? `
      <div class="ws-add-drawer">
        <input id="ws-add-path-input" type="text" class="ws-input" style="flex:1;" placeholder="输入仓库绝对路径（例如 /path/to/your-repo）" />
        <button type="button" class="ws-btn primary" onclick="apiAddWorkspaceFromInput()">确认纳管</button>
        <button type="button" class="ws-btn" onclick="toggleWorkspaceAddBar()">收起</button>
      </div>
    `
    : '';

  const rowsHtml =
    filtered.length === 0
      ? `<div class="ws-row" style="align-items:center;padding:28px;color:var(--ink-2);cursor:default;">
          ${wsState ? '当前筛选条件下无匹配仓库（可清空搜索词或切换筛选标签）。' : '正在扫描本机 Git 仓库...'}
        </div>`
      : filtered
          .map(w => {
            const isSel = selectedId === w.id;
            const isChecked = checkedSet.has(w.id);
            const dotClass =
              w.health === 'healthy'
                ? 'healthy'
                : w.health === 'partial'
                  ? 'partial'
                  : 'uninitialized';
            const docScore = [w.docs.agents_md, w.docs.context_md, w.docs.coding_standards_md].filter(Boolean).length;
            const m = w.matt;
            const mattCls = m?.configured ? 'ok' : m && (m.issue_tracker_md || m.domain_md) ? 'warn' : '';
            const mattLabel = m?.configured
              ? `Matt·${m.detected_tracker}`
              : `+ Matt(${m?.detected_tracker || 'local'})`;

            const aociCls =
              w.aoci.state === 'aligned'
                ? 'ok'
                : w.aoci.state === 'skeleton' || w.aoci.state === 'drift'
                  ? 'warn'
                  : '';
            const aociLabel =
              w.aoci.state === 'aligned'
                ? `AOCI ${w.aoci.indexed_entries}`
                : w.aoci.state === 'skeleton'
                  ? `AOCI 0/${w.aoci.missing_entries || w.aoci.baseline_files}`
                  : w.aoci.state === 'drift'
                    ? `AOCI 漂移`
                    : '+ AOCI';

            const docCls = docScore === 3 ? 'ok' : docScore > 0 ? 'warn' : '';
            const mcpCls = w.project_mcp.has_mcp_json ? 'ok' : '';
            const hookCls = w.hooks.hooks_path_active ? 'ok' : '';

            const profileOptions = profiles
              .map(
                p =>
                  `<option value="${escAttr(p)}" ${w.profile === p ? 'selected' : ''}>${escHtml(p)}</option>`
              )
              .join('');

            return `
              <div class="ws-row ${isSel ? 'selected' : ''}" data-workspace-id="${escAttr(w.id)}" onclick="selectWorkspace('${escAttr(w.id)}')">
                <div class="ws-row-top">
                  <div class="ws-row-identity">
                    <input type="checkbox" class="ws-check" ${isChecked ? 'checked' : ''} onclick="event.stopPropagation();toggleWorkspaceCheck('${escAttr(w.id)}')" />
                    <span class="ws-dot ${dotClass}"></span>
                    <span class="ws-name">${escHtml(w.name)}</span>
                    <span class="ws-meta-pill ${w.registered ? 'managed' : ''}">${w.registered ? '已纳管' : '发现'}</span>
                    ${w.git.branch ? `<span class="ws-meta-pill">${escHtml(w.git.branch)}</span>` : ''}
                    ${w.git.remote_repo ? `<span class="ws-meta-pill">${escHtml(w.git.remote_repo)}</span>` : ''}
                  </div>
                  <div class="ws-row-controls" onclick="event.stopPropagation()">
                    <select class="ws-select" title="绑定 Plinth Profile" onchange="apiUpdateWorkspaceProfile('${escAttr(w.id)}','${escAttr(w.path)}',this.value)">
                      ${profileOptions}
                    </select>
                    ${
                      !w.registered
                        ? `<button type="button" class="ws-btn" onclick="apiRegisterWorkspace('${escAttr(w.id)}','${escAttr(w.path)}','${escAttr(w.profile)}')">纳管</button>`
                        : ''
                    }
                    <button type="button" class="ws-btn emerald" onclick="apiBootstrapWorkspace('${escAttr(w.id)}','${escAttr(w.path)}')">一键全配</button>
                  </div>
                </div>
                <div class="ws-row-bottom">
                  <span class="ws-path" title="${escAttr(w.path)}">${escHtml(shortenHomePath(w.path))}</span>
                  <div class="ws-chips" onclick="event.stopPropagation()">
                    <button type="button" class="ws-chip ${mattCls}" title="点击一键配置本仓库 Matt 套件 (docs/agents/* + ## Agent skills)" onclick="apiSetupMattWorkspace('${escAttr(w.id)}','${escAttr(w.path)}','auto')"><span class="ws-chip-dot"></span>${escHtml(mattLabel)}</button>
                    <button type="button" class="ws-chip ${aociCls}" title="点击运行 AOCI ${w.aoci.initialized ? 'Scan' : 'Init+Scan'}" onclick="apiWorkspaceAoci('${escAttr(w.id)}','${escAttr(w.path)}','${w.aoci.initialized ? 'scan' : 'init_scan'}')"><span class="ws-chip-dot"></span>${escHtml(aociLabel)}</button>
                    <button type="button" class="ws-chip ${docCls}" title="点击无损补齐缺失的 AGENTS.md / CONTEXT.md / CODING_STANDARDS.md" onclick="apiBootstrapWorkspace('${escAttr(w.id)}','${escAttr(w.path)}',{docs_scaffold:true,hooks:false,project_mcp:false,aoci:false,matt_skills:false})"><span class="ws-chip-dot"></span>文档 ${docScore}/3</button>
                    <button type="button" class="ws-chip ${mcpCls}" title="点击按绑定 Profile 对齐项目级 .mcp.json" onclick="apiBootstrapWorkspace('${escAttr(w.id)}','${escAttr(w.path)}',{docs_scaffold:false,hooks:false,project_mcp:true,aoci:false,matt_skills:false})"><span class="ws-chip-dot"></span>${w.project_mcp.has_mcp_json ? `MCP ${w.project_mcp.servers.length}` : '+ MCP'}</button>
                    <button type="button" class="ws-chip ${hookCls}" title="点击创建 .githooks/pre-commit 并激活 core.hooksPath" onclick="apiBootstrapWorkspace('${escAttr(w.id)}','${escAttr(w.path)}',{docs_scaffold:false,hooks:true,project_mcp:false,aoci:false,matt_skills:false})"><span class="ws-chip-dot"></span>${w.hooks.hooks_path_active ? 'Hooks ✓' : '+ Hooks'}</button>
                  </div>
                </div>
              </div>
            `;
          })
          .join('');

  const html = `
    <div class="ws-root">
      <div class="ws-header">
        <div class="ws-header-left">
          <span class="ws-title">仓库工作区控制面</span>
          <div class="ws-kpi-strip">
            <span class="ws-kpi">仓库 <strong>${workspaces.length}</strong></span>
            <span class="ws-kpi">Matt <strong>${mattCount}</strong></span>
            <span class="ws-kpi">AOCI <strong>${aociCount}</strong></span>
            <span class="ws-kpi">护栏 <strong>${hookCount}</strong></span>
          </div>
        </div>
        <div class="ws-header-actions">
          ${pstackBtnHtml}
          <button type="button" class="ws-btn" onclick="toggleWorkspaceAddBar()">+ 添加路径</button>
          <button type="button" class="ws-btn" onclick="refreshWorkspaces()">重新扫描</button>
        </div>
      </div>

      ${addDrawerHtml}

      <div class="ws-toolbar">
        <div class="ws-tabs">${filterTabs}</div>
        <div class="ws-search-wrap">
          <input id="ws-filter-search" type="text" class="ws-input" value="${escAttr(searchRaw)}" placeholder="搜索仓库名 / 分支 / 路径..." oninput="onWorkspaceSearchInput(this.value)" />
        </div>
      </div>

      ${batchBarHtml}

      <div class="ws-list">
        ${rowsHtml}
      </div>
    </div>
  `;

  return {
    html,
    counterText: `显示 ${filtered.length} / ${workspaces.length} 个仓库`,
    initializedReadmeDoc: null,
    clearAnimateRows: true,
  };
}

function renderWorkspaceRightSurface(
  ctx: ViewRenderContext,
  ws: WorkspaceInspection
): RightSurfaceViewPatch {
  const collapsed = !ctx.ui.rightOpen;
  const matt = ws.matt;
  const flagRow = (label: string, ok: boolean, detail: string) => `
    <div class="ws-ins-row">
      <span style="color:var(--ink-1);">${escHtml(label)}</span>
      <span style="font-family:var(--font-mono);font-size:10.5px;color:${ok ? 'var(--emerald)' : 'var(--amber)'};font-weight:600;text-align:right;">${escHtml(detail)}</span>
    </div>
  `;

  const detectedTracker = matt?.detected_tracker || 'local';
  const mattDetail = matt
    ? matt.configured
      ? `已对齐 (${detectedTracker}${matt.triage_labels_md ? ' + triage' : ''})`
      : `待配置 · 识别为 ${detectedTracker}`
    : '未检测';

  const bodyHtml = `
    <div class="ws-ins-card" style="border-left:3px solid ${ws.health === 'healthy' ? 'var(--emerald)' : 'var(--amber)'};">
      <div style="display:flex;justify-content:space-between;align-items:center;gap:8px;">
        <strong style="font-size:14px;color:var(--ink-0);">${escHtml(ws.name)}</strong>
        <span class="ws-meta-pill ${ws.registered ? 'managed' : ''}">${ws.registered ? '已纳管' : '自动发现'}</span>
      </div>
      <div style="font-family:var(--font-mono);font-size:10.5px;color:var(--ink-2);word-break:break-all;">${escHtml(ws.path)}</div>
      <div style="display:flex;gap:5px;flex-wrap:wrap;">
        <span class="ws-meta-pill">Profile: ${escHtml(ws.profile)}</span>
        ${ws.git.branch ? `<span class="ws-meta-pill">${escHtml(ws.git.branch)}</span>` : ''}
        ${ws.git.remote_repo ? `<span class="ws-meta-pill">${escHtml(ws.git.remote_repo)}</span>` : '<span class="ws-meta-pill">Local</span>'}
        <span class="ws-meta-pill">未提交: ${ws.git.dirty_count}</span>
      </div>
    </div>

    <div class="ws-ins-card">
      <div class="ws-ins-title"><span>7 维自动探测清单</span><span>${ws.missing_items.length === 0 ? '全绿' : `${ws.missing_items.length} 项待补`}</span></div>
      ${flagRow('Matt 套件', !!matt?.configured, mattDetail)}
      ${flagRow('AOCI 认知地图', ws.aoci.state === 'aligned', ws.aoci.detail)}
      ${flagRow('AGENTS / CLAUDE', ws.docs.agents_md || ws.docs.claude_md, ws.docs.agents_md ? (ws.docs.agents_has_aoci_block ? 'AGENTS (含 AOCI)' : 'AGENTS.md') : ws.docs.claude_md ? 'CLAUDE.md' : '缺失')}
      ${flagRow('CONTEXT + STD', ws.docs.context_md && ws.docs.coding_standards_md, `${ws.docs.context_md ? 'CONTEXT✓' : 'CONTEXT✗'} · ${ws.docs.coding_standards_md ? 'STD✓' : 'STD✗'}`)}
      ${flagRow('项目 .mcp.json', ws.project_mcp.has_mcp_json, ws.project_mcp.has_mcp_json ? ws.project_mcp.servers.join(', ') || '已就绪' : '缺失')}
      ${flagRow('Pre-commit 护栏', ws.hooks.hooks_path_active, ws.hooks.hooks_path_active ? (ws.hooks.configured_hooks_path || '.githooks') : '未激活')}
      ${flagRow('本地验证 (verify)', !!matt?.has_verify_skill, matt?.has_verify_skill ? '已检测到验证脚本' : '未配置')}
    </div>

    <div class="ws-ins-card" style="border-left:2px solid var(--amber);">
      <div class="ws-ins-title"><span>Matt 套件 · 免问答一键配置</span></div>
      <div style="font-size:11px;color:var(--ink-2);line-height:1.5;">
        直接复用 <code style="font-family:var(--font-mono);">setup-matt-pocock-skills</code> 官方模板，无损生成 <code style="font-family:var(--font-mono);">docs/agents/*</code> 与 <code style="font-family:var(--font-mono);">## Agent skills</code>。
      </div>
      <div style="display:flex;gap:6px;align-items:center;">
        <select id="ws-matt-tracker-select" class="ws-select" style="flex:1;height:28px;">
          <option value="auto" selected>自动推断（${escHtml(detectedTracker)}）</option>
          <option value="github">GitHub Issues (gh)</option>
          <option value="gitlab">GitLab Issues (glab)</option>
          <option value="local">Local (.scratch/)</option>
        </select>
        <button type="button" class="ws-btn primary" style="height:28px;" onclick="apiSetupMattWorkspace('${escAttr(ws.id)}','${escAttr(ws.path)}')">配 Matt</button>
      </div>
    </div>

    <div class="ws-ins-card">
      <div class="ws-ins-title"><span>一键治理动作（无损不覆盖）</span></div>
      <button type="button" class="ws-btn primary" style="width:100%;height:30px;" onclick="apiBootstrapWorkspace('${escAttr(ws.id)}','${escAttr(ws.path)}')">一键全套装配（Matt + 文档 + 护栏 + MCP + AOCI）</button>
      <div style="display:grid;grid-template-columns:1fr 1fr;gap:6px;">
        <button type="button" class="ws-btn" onclick="apiBootstrapWorkspace('${escAttr(ws.id)}','${escAttr(ws.path)}',{docs_scaffold:true,hooks:false,project_mcp:false,aoci:false,matt_skills:false})">补齐文档骨架</button>
        <button type="button" class="ws-btn" onclick="apiBootstrapWorkspace('${escAttr(ws.id)}','${escAttr(ws.path)}',{docs_scaffold:false,hooks:true,project_mcp:false,aoci:false,matt_skills:false})">启用 Git 护栏</button>
        <button type="button" class="ws-btn" onclick="apiBootstrapWorkspace('${escAttr(ws.id)}','${escAttr(ws.path)}',{docs_scaffold:false,hooks:false,project_mcp:true,aoci:false,matt_skills:false})">对齐 .mcp.json</button>
        <button type="button" class="ws-btn" onclick="apiWorkspaceAoci('${escAttr(ws.id)}','${escAttr(ws.path)}','${ws.aoci.initialized ? 'scan' : 'init_scan'}')">${ws.aoci.initialized ? 'AOCI Scan' : 'AOCI Init+Scan'}</button>
      </div>
      ${ws.aoci.initialized ? `<button type="button" class="ws-btn" style="width:100%;" onclick="apiWorkspaceAoci('${escAttr(ws.id)}','${escAttr(ws.path)}','verify')">运行 AOCI Verify 校验</button>` : ''}
      ${
        ws.registered
          ? `<button type="button" class="ws-btn danger" style="width:100%;" onclick="apiRemoveWorkspace('${escAttr(ws.id)}')">从 Plinth 移出纳管（不删本地文件）</button>`
          : `<button type="button" class="ws-btn emerald" style="width:100%;" onclick="apiRegisterWorkspace('${escAttr(ws.id)}','${escAttr(ws.path)}','${escAttr(ws.profile)}')">加入 env.toml 纳管清单</button>`
      }
    </div>
  `;

  return {
    collapsed,
    showBackBtn: false,
    title: `${ws.name} · 仓库治理`,
    bodyHtml,
  };
}

function renderCenterStageSurface(ctx: ViewRenderContext): CenterStageViewPatch {
  const { ui, workbench, filteredEquipment } = ctx;

  if (ui.selectedDomain === 'launchpad') {
    return renderLaunchpadStage(ctx);
  }
  if (ui.selectedDomain === 'workspaces') {
    return renderWorkspacesStage(ctx);
  }
  if (ui.selectedDomain === 'remote-sync') {
    return renderRemoteSyncStage(ctx);
  }
  if (ui.selectedDomain === 'settings') {
    return renderSettingsStage(ctx);
  }
  if (ui.selectedDomain === 'policies') {
    return renderPoliciesStage(ctx);
  }
  if (ui.selectedDomain === 'extensions') {
    return renderExtensionsStage(ctx);
  }
  if (ui.scenario === 'empty_bare' && workbench.equipment.length === 0) {
    return renderEmptyBareStage(ctx);
  }
  if (ui.selectedDomain === 'chassis') {
    return renderChassisStage();
  }

  if (filteredEquipment.length === 0) {
    return {
      html: `<div class="empty-scaffold" style="text-align:center;"><p style="color:var(--ink-2);">当前筛选条件下暂无匹配能力项。</p></div>`,
      counterText: `0 / ${workbench.equipment.length} 项`,
      initializedReadmeDoc: null,
      clearAnimateRows: false,
    };
  }

  if (ui.viewMode === 'cards') {
    return renderCardsStage(ctx);
  }
  return renderMatrixStage(ctx);
}

// ============================================================================
// Surface 8: Right Progressive Inspector Drawer
// ============================================================================

function renderContractAuditBlock(ctx: ViewRenderContext): string {
  const { ui, extensionRegistry } = ctx;
  if (!isExtensionEnabled(extensionRegistry, 'ext-contract-audit')) {
    return '';
  }
  return `
      <div class="detail-block" style="border-left:2px solid var(--emerald);" data-tip-title="已挂载扩展：契约审计器" data-tip="来自扩展插槽中心的运行中模块，可在「扩展插槽中心」自由卸载或替换。">
        <div class="section-kicker"><span>扩展 · API v1 契约审计</span><span style="color:var(--emerald);font-family:var(--font-mono);font-size:10px;">100% 合规</span></div>
        <div style="font-family:var(--font-mono);font-size:10.5px;color:var(--ink-2);">
          <div>最近调用：${ui.wireStats.lastRoute}</div>
          <div>累计调用：${ui.wireStats.calls} 次 · 修订号校验：${ui.wireStats.revChecked} 次</div>
        </div>
      </div>
    `;
}

function renderRightSurface(ctx: ViewRenderContext): RightSurfaceViewPatch {
  const { ui, workbench, equipmentDocs } = ctx;
  const harnesses = catalogRegistryFacade.getHarnessMeta();
  const mdToHtml = getMdRenderer(ctx);

  const collapsed = !ui.rightOpen;
  const auditCardHtml = renderContractAuditBlock(ctx);

  if (ui.selectedDomain === 'launchpad') {
    return renderLaunchpadRightSurface(ctx);
  }

  if (ui.selectedDomain === 'workspaces' && ctx.selectedWorkspaceId && ctx.workspacesState) {
    const ws = ctx.workspacesState.workspaces.find(w => w.id === ctx.selectedWorkspaceId);
    if (ws) {
      return renderWorkspaceRightSurface(ctx, ws);
    }
  }

  const item = ui.selectedEquipmentId
    ? workbench.equipment.find(e => e.id === ui.selectedEquipmentId) || null
    : null;

  if (!item) {
    const hostRowsHtml = harnesses
      .map(h => {
        const drifted = isHarnessDrifted(workbench, ui.outOfSyncPaths, h.harness, h.path);
        return `<div style="display:flex;justify-content:space-between;font-size:11.5px;padding:4px 0;border-bottom:1px solid rgba(255,255,255,0.04);" data-tip-title="${h.name}" data-tip-meta="${h.path}" data-tip="${drifted ? '该宿主磁盘文件与 env.toml 不一致，点击右上角写入同步即可对齐。' : '该宿主配置文件与 env.toml 字节级一致。'}">
              <span>${h.name}</span>
              <span style="color:${drifted ? 'var(--red)' : 'var(--emerald)'};font-weight:600;">${drifted ? '待同步' : '已对齐'}</span>
            </div>`;
      })
      .join('');

    const bodyHtml = `
        <div class="detail-block">
          <div class="section-kicker"><span>宿主同步状态</span></div>
          ${hostRowsHtml}
        </div>
        ${auditCardHtml}
        <div class="detail-block">
          <div class="section-kicker"><span>高级工具</span></div>
          <button type="button" class="btn-tac ghost" onclick="openTomlModal()" data-tip-title="编辑声明式源文件" data-tip-meta="PUT /manifest/toml" data-tip="直接查看或编辑 ~/.plinth/env.toml，保存时自动执行语法与密钥泄漏检测。">编辑原始 env.toml</button>
          <button type="button" class="btn-tac ghost" onclick="triggerConflictDemo()" data-tip-title="并发修改保护测试" data-tip-meta="HTTP 409" data-tip="模拟外部 CLI 修改 env.toml 后触发的版本号冲突。">模拟 409 并发冲突</button>
        </div>
      `;

    return {
      collapsed,
      showBackBtn: false,
      title: '系统健康与诊断',
      bodyHtml,
    };
  }

  const sourceName = String(item.source_name ?? item.source ?? '内置核心库');
  const transport = String(item.transport || 'skill_md');
  const endpoint = String(item.endpoint || item.path || 'builtin');
  const argsList = getStringArray(item.args);
  const envVarsList = getStringArray(item.env_vars);

  const docKey = `${item.id}::${ui.activeDocFile || ''}`;
  const isLoadingDoc = ui.docLoadingKey === docKey;
  const doc = equipmentDocs.get(docKey);

  const docViewMode = ui.docViewMode || 'outline';

  const frontmatterBlockHtml =
    doc && doc.frontmatter_raw
      ? `
      <div class="detail-block" style="border-left:2px solid var(--emerald);">
        <div class="section-kicker">
          <span>L1 · 每轮常驻注入 (Frontmatter)</span>
          <span class="pd-pill ok">${doc.frontmatter_bytes}B · ~${doc.frontmatter_tokens}t/轮</span>
        </div>
        <details class="pd-section">
          <summary><span><span class="pd-chev">▸</span>查看 Frontmatter YAML 原文</span><span class="pd-tok">按需展开</span></summary>
          <div class="pd-section-body"><pre class="code-box" style="margin:0;">${esc(doc.frontmatter_raw)}</pre></div>
        </details>
      </div>
    `
      : '';

  const companionFiles =
    doc && Array.isArray(doc.companion_files)
      ? (doc.companion_files as Array<{ rel_path: string; est_tokens: number }>)
      : [];
  const companionPillsHtml =
    doc && companionFiles.length > 1
      ? `
      <div class="pd-file-pills" style="margin-bottom:4px;">
        ${companionFiles
          .slice(0, 10)
          .map(cf => {
            const isAct = (doc.active_file || 'SKILL.md') === cf.rel_path;
            return `<button type="button" class="pd-file-pill ${isAct ? 'active' : ''}" onclick="loadEquipmentDoc('${escAttr(item.id)}','${escAttr(cf.rel_path)}')">${esc(cf.rel_path)} (${cf.est_tokens}t)</button>`;
          })
          .join('')}
      </div>
    `
      : '';

  let docBodyHtml = '';
  if (isLoadingDoc) {
    docBodyHtml = `<div style="font-size:11.5px;color:var(--ink-2);padding:8px 0;">正在读取本机 ${item.kind === 'skill' ? 'SKILL.md' : 'README.md'} 章节结构...</div>`;
  } else if (doc) {
    if (docViewMode === 'raw') {
      docBodyHtml = `<pre class="code-box" style="max-height:360px;overflow:auto;">${esc(doc.raw_markdown)}</pre>`;
    } else if (docViewMode === 'rendered') {
      docBodyHtml = `<div class="pd-section-body" style="border:1px solid var(--seam);border-radius:3px;max-height:380px;overflow:auto;">${mdToHtml(doc.raw_markdown)}</div>`;
    } else {
      const sections = Array.isArray(doc.sections) ? doc.sections : [];
      docBodyHtml =
        sections.length > 0
          ? sections
              .map(
                (sec, idx) => `
              <details class="pd-section" ${idx === 0 ? 'open' : ''}>
                <summary>
                  <span style="min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;"><span class="pd-chev">▸</span>${'·'.repeat(Math.max(0, sec.level - 1))} ${esc(sec.title)}</span>
                  <span class="pd-tok">~${sec.est_tokens}t</span>
                </summary>
                <div class="pd-section-body">${mdToHtml(sec.body)}</div>
              </details>
            `
              )
              .join('')
          : `<div class="pd-section-body">${mdToHtml(doc.raw_markdown)}</div>`;
    }
  }

  const docFileLabel = doc ? esc(doc.doc_type) : item.kind === 'skill' ? 'SKILL.md' : 'README.md';
  const sourcePathLine =
    doc && doc.source_path
      ? `<div style="font-family:var(--font-mono);font-size:10px;color:var(--ink-2);word-break:break-all;">${esc(doc.source_path)} · 正文 ${doc.body_bytes}B (~${doc.body_tokens}t 按需加载)</div>`
      : '';

  const bodyHtml = `
      <div class="detail-block" style="border-left:3px solid var(--red);">
        <div style="display:flex;justify-content:space-between;align-items:center;gap:8px;">
          <strong style="font-size:14px;color:var(--ink-0);">${esc(item.name)}</strong>
          <button type="button" class="tac-icon-btn" style="height:24px;" onclick="apiEquipmentCommand('${escAttr(item.id)}',{action:'toggle_hotbar'})" data-tip-title="常驻槽开关" data-tip="钉入常驻槽后，开启网关懒加载模式时仍直接暴露给 Agent。">${item.hotbar ? '移出常驻槽' : '钉入常驻槽'}</button>
        </div>
        <p class="pd-summary-clamp">${esc(item.summary)}</p>
        <div class="pd-meta-strip">
          <span class="pd-pill accent">${item.kind === 'mcp' ? 'MCP 服务' : 'Skill 芯片'}</span>
          <span class="pd-pill">${item.weight.tokens}t · ${item.weight.tools} 工具</span>
          <span class="pd-pill">${esc(sourceName)}</span>
        </div>
      </div>

      ${frontmatterBlockHtml}

      <div class="detail-block">
        <div class="pd-mode-bar">
          <span class="section-kicker" style="margin:0;"><span>L2 · ${docFileLabel} 渐进披露</span></span>
          <div class="pd-mode-tabs">
            <button type="button" class="pd-mode-btn ${docViewMode === 'outline' ? 'active' : ''}" onclick="setDocViewMode('outline')">大纲</button>
            <button type="button" class="pd-mode-btn ${docViewMode === 'rendered' ? 'active' : ''}" onclick="setDocViewMode('rendered')">全文</button>
            <button type="button" class="pd-mode-btn ${docViewMode === 'raw' ? 'active' : ''}" onclick="setDocViewMode('raw')">源码</button>
          </div>
        </div>
        ${sourcePathLine}
        ${companionPillsHtml}
        <div style="display:flex;flex-direction:column;gap:6px;">${docBodyHtml}</div>
        <div style="display:flex;gap:6px;margin-top:4px;">
          <button type="button" class="btn-tac ghost" style="flex:1;" onclick="openCapabilityReadme('${escAttr(item.id)}')">全屏 / GitHub README</button>
          <button type="button" class="btn-tac ghost" onclick="apiRefreshWorkbenchProbe()">实时探针</button>
        </div>
      </div>

      <details class="pd-section">
        <summary><span><span class="pd-chev">▸</span>L3 · 启动参数、环境变量与 env.toml</span><span class="pd-tok">高级</span></summary>
        <div class="pd-section-body" style="display:flex;flex-direction:column;gap:8px;">
          <pre class="code-box" style="margin:0;">transport = "${esc(transport)}"
endpoint  = "${esc(endpoint)}"
args      = ${formatTomlStringList(argsList)}
harnesses = ${formatTomlStringList(item.harnesses || [])}</pre>
          <pre class="code-box" style="margin:0;">[equipment.${esc(item.id)}]
ownership = "${esc(item.ownership)}"
env_vars  = ${formatTomlStringList(envVarsList)}</pre>
        </div>
      </details>

      ${auditCardHtml}
    `;

  return {
    collapsed,
    showBackBtn: true,
    title: `${item.name} · 渐进详情`,
    bodyHtml,
  };
}

// ============================================================================
// Surface 9: Bottom Diagnostics Drawer
// ============================================================================

function renderBottomDrawerSurface(ctx: ViewRenderContext): BottomDrawerViewPatch {
  const { ui, workbench, diagnostics, extensionRegistry, liveDiff } = ctx;
  const harnesses = catalogRegistryFacade.getHarnessMeta();

  const dirtyCount = ui.outOfSyncPaths.size;
  const drawerHeightPx = ui.drawerOpen ? ui.drawerHeight : 40;
  const gridVisible = Boolean(ui.drawerOpen);
  const toggleBtnText = ui.drawerOpen ? '收起 ⌘J' : '控制台 ⌘J';
  const diffStatText = dirtyCount > 0 ? `${dirtyCount} 项待对齐` : '已对齐';
  const diffStatColor = dirtyCount > 0 ? 'var(--red)' : 'var(--emerald)';
  const snapStatText = workbench.latest_snapshot_id || '无快照';
  const showExtBay = isExtensionEnabled(extensionRegistry, 'ext-kv-prefix');

  if (!ui.drawerOpen) {
    return {
      drawerHeightPx,
      gridVisible,
      toggleBtnText,
      diffStatText,
      diffStatColor,
      snapStatText,
      showExtBay,
      extBayHtml: null,
      diffRouteTagText: null,
      diffRouteTagColor: null,
      diffBodyHtml: null,
      wsBodyHtml: null,
      snapBodyHtml: null,
    };
  }

  const leases = getLeases(workbench);
  const stability =
    dirtyCount > 0
      ? '84.2%（待同步扰动）'
      : leases.length > 0
        ? '96.8%（租约隔离）'
        : '99.6%（前缀稳定）';
  const hotbarCount = workbench.gateway.hotbar.length;
  const extBayHtml = showExtBay
    ? `
        <div class="bay-head">
          <span style="color:var(--cyan);">扩展舱 · KV-Cache 前缀稳定度</span>
          <span style="font-size:10px;color:var(--ink-3);">可卸载</span>
        </div>
        <div class="bay-body">
          <div class="wire-row"><span>前缀命中预测</span><strong style="color:var(--emerald);">${stability}</strong></div>
          <div class="wire-row"><span>常驻槽固定前缀</span><span>${hotbarCount} 项锚定</span></div>
          <div class="wire-row"><span>懒加载隔离省熵</span><span>${workbench.gateway.enabled ? '已开启' : '未开启'}</span></div>
        </div>
      `
    : null;

  let diffRouteTagText: string;
  let diffRouteTagColor: string;
  let diffBodyHtml: string;

  if (ui.bayDiffMode === 'sha') {
    const latestGenId = String(workbench.latest_snapshot_id || 'HEAD');
    diffRouteTagText = `GET /generations/${latestGenId}/diff`;
    diffRouteTagColor = 'var(--emerald)';

    if (ui.scenario === 'live' && liveDiff.length > 0) {
      diffBodyHtml = liveDiff
        .map(d => {
          const isOut = d.status !== 'unchanged' && d.status !== 'intact' && d.status !== 'same';
          const shortSha = (s: string | null | undefined) => (s ? s.slice(0, 8) : 'none');
          return `<div class="wire-row"><span>${esc(d.target_path)}</span><span style="color:${isOut ? 'var(--red)' : 'var(--emerald)'};font-weight:700;">${esc(d.status)} (${shortSha(d.snapshot_sha)} → ${shortSha(d.current_sha)})</span></div>`;
        })
        .join('');
    } else {
      diffBodyHtml = harnesses
        .map(h => {
          const drifted = isHarnessDrifted(workbench, ui.outOfSyncPaths, h.harness, h.path);
          return `<div class="wire-row" data-tip-title="${h.name} 磁盘比对" data-tip="${drifted ? '当前磁盘哈希与期望态不一致，点击右上角写入同步对齐。' : '当前磁盘文件与最近快照字节级完全一致。'}">
          <span>${h.path}</span>
          <span style="color:${drifted ? 'var(--red)' : 'var(--emerald)'};font-weight:700;">${drifted ? '待同步 (a94f → e81b)' : '一致 (a94f1c08)'}</span>
        </div>`;
        })
        .join('');
    }
  } else {
    diffRouteTagText = '二期规划：GET /api/v1/plan';
    diffRouteTagColor = '#FF6EA3';
    const equippedPreview = workbench.equipment
      .filter(e => e.ownership === 'equipped')
      .slice(0, 4)
      .map(
        e =>
          `<div class="diff-add">+ 投影 "${e.id}" → [${(e.harnesses || []).join(', ')}]</div>`
      )
      .join('');
    const openBreakers = getOpenBreakers(workbench);
    const conflictLine = openBreakers.length
      ? `<div class="diff-del">- 检测到 ~/.codex/config.toml 外部篡改</div>`
      : '';
    diffBodyHtml = `
        <div class="diff-add">+ revision = "${workbench.revision}"</div>
        ${equippedPreview}
        ${conflictLine}
      `;
  }

  const events = Array.isArray(workbench.recent_events) ? workbench.recent_events : [];
  const wsBodyHtml = events
    .map(ev => {
      const ts = String(ev.ts ?? '');
      const kind = String(ev.event_type ?? '');
      const detail = esc(ev.detail ?? '');
      const latency = ev.latency_ms ?? '';
      return `
      <div class="wire-row">
        <div style="min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">
          <span style="color:var(--ink-3);">${ts}</span>
          <span style="color:var(--red);margin-left:5px;">[${kind}]</span>
          <span style="margin-left:5px;color:var(--ink-1);">${detail}</span>
        </div>
        <span style="color:var(--ink-3);">${latency}ms</span>
      </div>
    `;
    })
    .join('');

  const snapBodyHtml =
    diagnostics.generations.length > 0
      ? diagnostics.generations
          .map(
            (g, i) => `
      <div class="wire-row">
        <div style="min-width:0;">
          <div><strong style="color:${i === 0 ? 'var(--emerald)' : '#fff'};">${g.id}</strong> <span style="color:var(--ink-3);">${g.created_at}</span></div>
          <div style="font-size:10.5px;color:var(--ink-2);white-space:nowrap;overflow:hidden;text-overflow:ellipsis;">${g.reason}</div>
        </div>
        <div style="display:flex;gap:4px;">
          <button type="button" class="kbd" onclick="apiRollback('${g.id}', true)" data-tip-title="回档预检" data-tip="仅校验还原 ${g.id} 会影响哪些文件，不真正改写磁盘。">预检</button>
          <button type="button" class="kbd" onclick="apiRollback('${g.id}', false)" data-tip-title="恢复快照 ${g.id}" data-tip="立即将全部 5 个宿主配置文件无损还原到此快照状态。">回档</button>
        </div>
      </div>
    `
          )
          .join('')
      : '<div style="color:var(--ink-3);">暂无历史快照</div>';

  return {
    drawerHeightPx,
    gridVisible,
    toggleBtnText,
    diffStatText,
    diffStatColor,
    snapStatText,
    showExtBay,
    extBayHtml,
    diffRouteTagText,
    diffRouteTagColor,
    diffBodyHtml,
    wsBodyHtml,
    snapBodyHtml,
  };
}

// ============================================================================
// Surface 10: Bulk Action Bar
// ============================================================================

function renderBulkBarSurface(ctx: ViewRenderContext): BulkBarViewPatch {
  const count = ctx.ui.multiSelected.size;
  return {
    visible: count > 0,
    countText: `已选 ${count} 项`,
  };
}

// ============================================================================
// Public Factory & Default Instance
// ============================================================================

// ============================================================================
// Prompt Launchpad / Agent Super-Control Port (Stage + Right Slash Cheatsheet)
// ============================================================================

interface LaunchpadTemplateDef {
  id: string;
  name: string;
  tag: string;
  desc: string;
  slashPrefix: string;
  opening: string;
  defaultConstraints: string[];
  defaultEffort: string;
  defaultMode: string;
}

const LAUNCHPAD_TEMPLATES: LaunchpadTemplateDef[] = [
  {
    id: 'clarify',
    name: '需求澄清',
    tag: '/ask',
    desc: '先读代码再反问 1–3 个关键决策，严禁直接写码',
    slashPrefix: '/ask',
    opening:
      '请先阅读本仓库相关真实源码与约束，不要直接修改代码。用极简中文给我 2–3 个带推荐项的方案或反问，确认边界与验收标准后再动手。',
    defaultConstraints: ['clarify_first', 'read_only'],
    defaultEffort: 'medium',
    defaultMode: 'plan',
  },
  {
    id: 'ship',
    name: '深度交付',
    tag: '/ship',
    desc: '按证据改码 -> 全量测试 -> 真实产物验证一步到位',
    slashPrefix: '/ship',
    opening:
      '请端到端完成以下开发交付：先读相关源码与测试，最小改动实现需求，最后跑全量检查与测试，并在回复中给出可点击的文件路径与真实命令输出。',
    defaultConstraints: ['plan_first', 'full_tests'],
    defaultEffort: 'high',
    defaultMode: 'auto',
  },
  {
    id: 'ui_fix',
    name: '前端精修',
    tag: '/ui-fix',
    desc: '专用 CSS 精修 + 1440×900 真实截图肉眼验收',
    slashPrefix: '/ui-fix',
    opening:
      '请修复以下前端界面与交互问题：使用独立作用域 CSS 保证边框/对比度/无裁切，改完后必须重新构建并在 1440×900 无头浏览器截取真实页面截图且逐像素肉眼验收。',
    defaultConstraints: ['visual_proof', 'full_tests'],
    defaultEffort: 'high',
    defaultMode: 'auto',
  },
  {
    id: 'debug',
    name: '根因排错',
    tag: 'DEBUG',
    desc: '先复现定位第一性根因 -> 补回归测试 -> 验证通过',
    slashPrefix: '',
    opening:
      '请先基于日志/测试复现问题并定位真正根因（禁止猜测或打补丁掩盖），给出根因说明后做最小精准修复，并补充回归测试验证通过。',
    defaultConstraints: ['full_tests'],
    defaultEffort: 'high',
    defaultMode: 'auto',
  },
  {
    id: 'audit',
    name: '架构审计',
    tag: '/audit',
    desc: '零改动体检：按 P0/P1/P2 输出文件与行号证据',
    slashPrefix: '/audit',
    opening:
      '请执行严格只读代码与架构审计（严禁修改任何文件）。按 P0 严重缺陷 / P1 隐患 / P2 建议分级输出，每条必须附带 file:// 文件路径与行号及具体根因。',
    defaultConstraints: ['read_only', 'use_aoci'],
    defaultEffort: 'high',
    defaultMode: 'plan',
  },
  {
    id: 'retro',
    name: '复盘沉淀',
    tag: '/learn',
    desc: '提炼踩坑教训，沉淀为可复用的 Rule / Skill',
    slashPrefix: '/learn',
    opening:
      '请复盘最近这次任务中的关键架构决策与踩坑点，提炼出高信噪比的防坑规范，建议沉淀到合适的项目文档、Rule 或 Skill 中（先给草案确认）。',
    defaultConstraints: ['clarify_first'],
    defaultEffort: 'medium',
    defaultMode: 'plan',
  },
];

const LAUNCHPAD_CONSTRAINTS: Array<{ id: string; label: string; rule: string }> = [
  {
    id: 'clarify_first',
    label: '先反问确认意图',
    rule: '动手改码前，先列出 1–3 个未决关键点并给出推荐项，等我确认后再写代码。',
  },
  {
    id: 'plan_first',
    label: '先出 3–6 步计划',
    rule: '先输出简洁的 3–6 步执行清单（标明涉及文件与验证命令），再按步骤推进。',
  },
  {
    id: 'visual_proof',
    label: '必须 1440×900 截图验收',
    rule: '任何 UI 改动完成后，必须用真实无头浏览器在 1440×900 截图并亲自读取图片确认无换行错位/无按钮裁切。',
  },
  {
    id: 'read_only',
    label: '严格只读不改码',
    rule: '本轮严格只读分析与方案讨论，禁止编辑任何源码文件或执行破坏性命令。',
  },
  {
    id: 'full_tests',
    label: '强制全量测试闭环',
    rule: '完成修改后必须执行项目全量单测、类型检查与构建，确保 0 报错后再交付。',
  },
  {
    id: 'use_aoci',
    label: '优先复用仓库地图',
    rule: '如本仓库存在可用的 AOCI 索引或 CONTEXT.md / CODING_STANDARDS.md，先读取架构地图再精读目标源码。',
  },
];

const BUILTIN_SLASH_COMMANDS: Array<{ cmd: string; desc: string }> = [
  { cmd: '/grill-me', desc: '交互式深度追问，把模糊想法拷打成清晰设计方案再动工' },
  { cmd: '/plan', desc: '先拆解复杂任务的详细分步实施计划，不急着改码' },
  { cmd: '/boost', desc: '高难度架构/排错任务开启深度思考、多视角核验模式' },
  { cmd: '/goal', desc: '长程自主攻坚模式，持续验证直到目标彻底达成' },
  { cmd: '/learn', desc: '把本次踩坑与修正沉淀为长期有效的 Skill / Rule' },
  { cmd: '/compact', desc: '压缩清理过长对话上下文，释放推理窗口' },
];

const DEFAULT_LAUNCHPAD_DRAFT: LaunchpadDraftState = {
  repoId: '',
  templateId: 'ship',
  idea: '',
  constraints: ['plan_first', 'full_tests'],
  effort: 'high',
  mode: 'auto',
  model: 'pro',
  lastCliCmd: '',
  lastLaunchedId: null,
  lastMessage: '',
  dispatching: false,
};

function assembleLaunchpadPrompt(
  draft: LaunchpadDraftState,
  workspaces: WorkspaceInspection[] = []
): { prompt: string; title: string; repoPath: string | null; estTokens: number } {
  const tpl =
    LAUNCHPAD_TEMPLATES.find(t => t.id === draft.templateId) || LAUNCHPAD_TEMPLATES[1];
  const ws = draft.repoId ? workspaces.find(w => w.id === draft.repoId) || null : null;
  const ideaText = (draft.idea || '').trim();

  const lines: string[] = [];
  if (tpl.slashPrefix) {
    lines.push(`${tpl.slashPrefix} ${ideaText || '（请在此填入你的一句话任务目标）'}`);
    lines.push('');
  }

  lines.push(`## 任务目标`);
  lines.push(ideaText || '（在左侧「一句话需求」框输入你的想法，右侧将实时生成高信噪比结构化提示词）');
  lines.push('');

  if (ws) {
    lines.push(`## 目标仓库上下文`);
    lines.push(`- 仓库：\`${ws.name}\`（路径：\`${ws.path}\`）`);
    if (ws.git.branch) {
      lines.push(
        `- 分支：\`${ws.git.branch}\`${ws.git.remote_repo ? ` · 远端：\`${ws.git.remote_repo}\`` : ''}`
      );
    }
    const caps: string[] = [];
    if (ws.docs.agents_md) caps.push('AGENTS.md');
    if (ws.docs.context_md) caps.push('CONTEXT.md');
    if (ws.docs.coding_standards_md) caps.push('CODING_STANDARDS.md');
    if (ws.aoci.initialized) caps.push(`AOCI(${ws.aoci.indexed_entries}/${ws.aoci.baseline_files})`);
    if (ws.matt?.configured) caps.push(`Matt(${ws.matt.detected_tracker})`);
    if (caps.length > 0) {
      lines.push(`- 已就绪治理资产：${caps.join(' · ')}`);
    }
    lines.push('');
  }

  lines.push(`## 执行策略（${tpl.name}）`);
  lines.push(tpl.opening);

  const activeRules = LAUNCHPAD_CONSTRAINTS.filter(c => draft.constraints.includes(c.id));
  if (activeRules.length > 0) {
    lines.push('');
    lines.push(`## 硬性约束与验收标准`);
    for (const r of activeRules) {
      lines.push(`- **${r.label}**：${r.rule}`);
    }
  }

  const prompt = lines.join('\n');
  // Rough mixed CJK + ASCII token estimate
  const cjk = (prompt.match(/[\u4e00-\u9fff]/g) || []).length;
  const estTokens = Math.max(1, Math.round(cjk * 1.4 + (prompt.length - cjk) / 3.8));
  const titleBase = ideaText ? ideaText.slice(0, 28) : tpl.name;
  const title = ws ? `[${ws.name}] ${titleBase}` : `[Launchpad] ${titleBase}`;

  return {
    prompt,
    title,
    repoPath: ws ? ws.path : null,
    estTokens,
  };
}

function renderLaunchpadStage(ctx: ViewRenderContext): CenterStageViewPatch {
  const workspaces = ctx.workspacesState?.workspaces || [];
  const draft = ctx.launchpadDraft || DEFAULT_LAUNCHPAD_DRAFT;
  const status = ctx.launchpadStatus;
  const assembled = assembleLaunchpadPrompt(draft, workspaces);

  const lsConnected = Boolean(status?.ls_connected);
  const lsPillCls = lsConnected ? 'ok' : 'warn';
  const lsPillText = lsConnected
    ? `LS 直连 · ${status?.ls_address || 'ready'}`
    : 'CLI 发射模式';

  const repoOptionsHtml = [
    `<option value="" ${!draft.repoId ? 'selected' : ''}>全局 / 不限定特定仓库</option>`,
    ...workspaces.map(
      w =>
        `<option value="${escAttr(w.id)}" ${draft.repoId === w.id ? 'selected' : ''}>${escHtml(w.name)}${w.git.branch ? ` (${escHtml(w.git.branch)})` : ''} — ${escHtml(shortenHomePath(w.path))}</option>`
    ),
  ].join('');

  const tplCardsHtml = LAUNCHPAD_TEMPLATES.map(t => {
    const active = draft.templateId === t.id;
    return `
      <button type="button" class="pl-tpl ${active ? 'active' : ''}" onclick="selectLaunchpadTemplate('${escAttr(t.id)}')">
        <div class="pl-tpl-top">
          <span class="pl-tpl-name">${escHtml(t.name)}</span>
          <span class="pl-tpl-tag">${escHtml(t.tag)}</span>
        </div>
        <span class="pl-tpl-desc">${escHtml(t.desc)}</span>
      </button>
    `;
  }).join('');

  const constraintChipsHtml = LAUNCHPAD_CONSTRAINTS.map(c => {
    const on = draft.constraints.includes(c.id);
    return `<button type="button" class="ws-chip ${on ? 'ok' : ''}" onclick="toggleLaunchpadConstraint('${escAttr(c.id)}')"><span class="ws-chip-dot"></span>${escHtml(c.label)}</button>`;
  }).join('');

  const resultBoxHtml =
    draft.lastMessage || draft.lastCliCmd
      ? `
        <div class="pl-result-box">
          <div style="display:flex;justify-content:space-between;align-items:center;gap:8px;">
            <strong>${escHtml(draft.lastMessage || '已生成发射命令')}</strong>
            ${draft.lastLaunchedId ? `<span class="ws-meta-pill managed">会话 ${escHtml(draft.lastLaunchedId.slice(0, 8))}</span>` : ''}
          </div>
          ${draft.lastCliCmd ? `<pre class="pl-result-cmd">${escHtml(draft.lastCliCmd)}</pre>` : ''}
        </div>
      `
      : '';

  const html = `
    <div class="pl-root">
      <div class="ws-header">
        <div class="ws-header-left">
          <span class="ws-title">Prompt 发射台</span>
          <span class="ws-chip ${lsPillCls}" onclick="refreshLaunchpadStatus()"><span class="ws-chip-dot"></span>${escHtml(lsPillText)}</span>
          <span class="ws-kpi">专属指令 <strong>${status?.custom_commands.length ?? 4}</strong></span>
        </div>
        <div class="ws-header-actions">
          <button type="button" class="ws-btn" onclick="refreshLaunchpadStatus()">检测端口</button>
        </div>
      </div>

      <div class="pl-grid">
        <div class="pl-col">
          <div class="pl-card">
            <div class="pl-card-head">
              <span class="pl-label">01 · 目标仓库与任务模板</span>
              <span class="pl-sub">联动本机 ${workspaces.length} 个仓库</span>
            </div>
            <select class="ws-select" style="width:100%;height:30px;font-size:12px;" onchange="setLaunchpadField('repoId', this.value)">
              ${repoOptionsHtml}
            </select>
            <div class="pl-tpl-grid">
              ${tplCardsHtml}
            </div>
          </div>

          <div class="pl-card">
            <div class="pl-card-head">
              <span class="pl-label">02 · 一句话说出你的想法</span>
              <span class="pl-sub">右侧自动补齐架构上下文与验收标准</span>
            </div>
            <textarea id="pl-idea-input" class="pl-textarea" placeholder="例如：把登录页改成左右分栏并修掉移动端按钮换行，或者：排查为什么 gateway 启动偶尔超时..." oninput="onLaunchpadIdeaInput(this.value)">${escHtml(draft.idea)}</textarea>

            <div class="pl-card-head" style="margin-top:2px;">
              <span class="pl-label">03 · 护栏约束芯片（点选开关）</span>
            </div>
            <div class="ws-chips">
              ${constraintChipsHtml}
            </div>

            <div class="pl-controls-row" style="margin-top:4px;padding-top:8px;border-top:1px solid var(--seam);">
              <label class="pl-field-inline">
                思考深度
                <select class="ws-select" onchange="setLaunchpadField('effort', this.value)">
                  <option value="medium" ${draft.effort === 'medium' ? 'selected' : ''}>medium</option>
                  <option value="high" ${draft.effort === 'high' ? 'selected' : ''}>high (推荐)</option>
                  <option value="xhigh" ${draft.effort === 'xhigh' ? 'selected' : ''}>xhigh</option>
                </select>
              </label>
              <label class="pl-field-inline">
                执行模式
                <select class="ws-select" onchange="setLaunchpadField('mode', this.value)">
                  <option value="auto" ${draft.mode === 'auto' ? 'selected' : ''}>auto</option>
                  <option value="plan" ${draft.mode === 'plan' ? 'selected' : ''}>plan (先规划)</option>
                  <option value="accept-edits" ${draft.mode === 'accept-edits' ? 'selected' : ''}>accept-edits</option>
                </select>
              </label>
              <label class="pl-field-inline">
                模型档位
                <select class="ws-select" onchange="setLaunchpadField('model', this.value)">
                  <option value="pro" ${draft.model === 'pro' ? 'selected' : ''}>pro</option>
                  <option value="flash" ${draft.model === 'flash' ? 'selected' : ''}>flash</option>
                </select>
              </label>
            </div>
          </div>
        </div>

        <div class="pl-col">
          <div class="pl-card">
            <div class="pl-card-head">
              <span class="pl-label">实时装配 · 高信噪比 Prompt</span>
              <span id="pl-preview-stats" class="pl-sub">${assembled.prompt.length} 字 · ~${assembled.estTokens}t</span>
            </div>
            <pre id="pl-preview-pre" class="pl-preview">${escHtml(assembled.prompt)}</pre>
            <div class="pl-action-bar">
              <button type="button" class="ws-btn primary" onclick="copyLaunchpadPrompt()">一键复制 Prompt</button>
              <button type="button" class="ws-btn" onclick="copyLaunchpadCli()">复制 agy 启动命令</button>
              <button type="button" class="ws-btn emerald" ${draft.dispatching ? 'disabled' : ''} onclick="apiDispatchLaunchpad()">${draft.dispatching ? '发射中...' : lsConnected ? '直连拉起新会话' : '生成发射指令'}</button>
            </div>
            ${resultBoxHtml}
          </div>
        </div>
      </div>
    </div>
  `;

  return {
    html,
    counterText: `Prompt 发射台 · ~${assembled.estTokens}t`,
    initializedReadmeDoc: null,
    clearAnimateRows: true,
  };
}

function renderLaunchpadRightSurface(ctx: ViewRenderContext): RightSurfaceViewPatch {
  const collapsed = !ctx.ui.rightOpen;
  const customCmds = ctx.launchpadStatus?.custom_commands || [
    { name: 'ask', description: '先读代码再反问 1–3 个关键决策，严禁直接改码', path: '~/.gemini/config/skills/ask/SKILL.md' },
    { name: 'ui-fix', description: '专用 CSS 精修 + 1440×900 无头截图肉眼验收闭环', path: '~/.gemini/config/skills/ui-fix/SKILL.md' },
    { name: 'ship', description: '端到端开发 + 全量测试 + 真实产物验收交付', path: '~/.gemini/config/skills/ship/SKILL.md' },
    { name: 'audit', description: '严格只读体检，按 P0/P1/P2 输出文件与行号证据', path: '~/.gemini/config/skills/audit/SKILL.md' },
  ];

  const customCardsHtml = customCmds
    .map(
      c => `
        <div class="pl-cmd-card">
          <div class="pl-cmd-head">
            <span class="pl-cmd-name">/${escHtml(c.name)}</span>
            <div class="pl-cmd-btns">
              <button type="button" class="pl-mini-btn" onclick="insertLaunchpadSlash('/${escAttr(c.name)}')">插入</button>
              <button type="button" class="pl-mini-btn" onclick="copySlashCommand('/${escAttr(c.name)}')">复制</button>
            </div>
          </div>
          <div class="pl-cmd-desc">${escHtml(c.description || '个人自定义斜杠快捷技能')}</div>
        </div>
      `
    )
    .join('');

  const builtinCardsHtml = BUILTIN_SLASH_COMMANDS.map(
    b => `
      <div class="pl-cmd-card">
        <div class="pl-cmd-head">
          <span class="pl-cmd-name">${escHtml(b.cmd)}</span>
          <div class="pl-cmd-btns">
            <button type="button" class="pl-mini-btn" onclick="insertLaunchpadSlash('${escAttr(b.cmd)}')">插入</button>
            <button type="button" class="pl-mini-btn" onclick="copySlashCommand('${escAttr(b.cmd)}')">复制</button>
          </div>
        </div>
        <div class="pl-cmd-desc">${escHtml(b.desc)}</div>
      </div>
    `
  ).join('');

  const bodyHtml = `
    <div class="ws-ins-card" style="border-left:3px solid var(--red);">
      <div class="ws-ins-title">
        <span>你的专属 /xxx 快捷指令</span>
        <span class="ws-meta-pill managed">0 启动开销</span>
      </div>
      <div style="font-size:11px;color:var(--ink-2);line-height:1.45;">
        位于 <code>~/.gemini/config/skills/</code>，已配置 <code>disable-model-invocation: true</code>，平时零 Token 占用，在对话中输入即瞬发。
      </div>
      <div style="display:flex;flex-direction:column;gap:6px;margin-top:2px;">
        ${customCardsHtml}
      </div>
    </div>

    <div class="ws-ins-card">
      <div class="ws-ins-title">
        <span>Antigravity 内置超控指令</span>
        <span class="ws-meta-pill">原生</span>
      </div>
      <div style="display:flex;flex-direction:column;gap:6px;margin-top:2px;">
        ${builtinCardsHtml}
      </div>
    </div>
  `;

  return {
    collapsed,
    showBackBtn: false,
    title: '快捷斜杠指令库 (/xxx)',
    bodyHtml,
  };
}

export function createCandidateViewRenderer(): ViewRenderer {
  return {
    formatTtl,
    assembleLaunchpadPrompt,
    renderHeaderView: renderHeaderSurface,
    renderHarnessRailHtml: renderHarnessRailSurface,
    renderLeftSidebarView: renderLeftSidebarSurface,
    renderGuardPodView: renderGuardPodSurface,
    renderBannersHtml: renderBannersSurface,
    renderToolbarView: renderToolbarSurface,
    renderStatusChipsHtml: renderStatusChips,
    renderCenterStageView: renderCenterStageSurface,
    renderRightSurfaceView: renderRightSurface,
    renderBottomDrawerView: renderBottomDrawerSurface,
    renderBulkBarView: renderBulkBarSurface,
  };
}

export const candidateViewRenderer: ViewRenderer = createCandidateViewRenderer();
