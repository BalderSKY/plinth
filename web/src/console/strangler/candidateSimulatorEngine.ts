import { catalogRegistryFacade } from './catalogRegistryFacade';
import type {
  DiagnosticsState,
  GenerationEntry,
  ScenarioBuildResult,
  SimulatorClock,
  SimulatorDispatchResult,
  SimulatorEngine,
  SimulatorState,
  SimulatorUiEffect,
} from './simulatorEngineContract';
import type { EquipmentRecord, WorkbenchPayload } from './workbenchEngineContract';
import { workbenchEngineFacade } from './workbenchEngineFacade';

const EQUIPMENT_ACTION_LABELS: Readonly<Record<string, string>> = {
  equip: '已启用',
  stash: '已停用',
  unseal: '已修复',
  toggle_hotbar: '已切换常驻槽',
};

const UNSEAL_CLEAR_EFFECTS = new Set(['sealed', 'corrupted', 'missing_env', 'drifted']);
const SECRET_KEY_RE = /sk-[a-zA-Z0-9]{8,}/;

interface SimSupplyChain {
  pinned: boolean;
  warning: string | null;
}

interface SimEquipment extends EquipmentRecord {
  effects: string[];
  seal_detail: string | null;
  supply_chain: SimSupplyChain;
  hotbar: boolean;
  locked: boolean;
  harnesses: string[];
  health_status: string;
}

interface SimHarness {
  harness: string;
  intact_count: number;
  managed_count: number;
  drifted_count: number;
  status: string;
}

interface SimGuard {
  running: boolean;
  paused: boolean;
  mode: string;
  open_breakers: string[];
  total_heals: number;
}

interface SimSet {
  id: string;
  label: string;
  desc: string;
  est_tokens: number;
  delta_tokens: number;
  active: boolean;
  mcps: string[];
  skills: string[];
  [key: string]: unknown;
}

interface SimSource {
  id: string;
  name: string;
  kind: string;
  url: string;
  enabled?: boolean;
  item_count?: number;
  status?: string;
}

interface SimLease {
  id: string;
  equipment_id: string;
  agent: string;
  reason: string;
  ttl_remaining_secs: number;
}

interface SimProposal {
  id: string;
  agent: string;
  action: string;
  target_id: string;
  summary: string;
  delta_tokens: number;
  status: string;
}

interface SimAuditEvent {
  id: number;
  ts: string;
  event_type: string;
  harness: string;
  target_path: string;
  detail: string;
  latency_ms: number;
  healed: boolean;
  [key: string]: unknown;
}

interface SimWorkbench extends WorkbenchPayload {
  revision: string;
  active_set_id: string;
  latest_snapshot_id: string | null;
  gateway: {
    enabled: boolean;
    hotbar: string[];
    default_lease_ttl_secs: number;
  };
  guard: SimGuard;
  harnesses: SimHarness[];
  equipment: SimEquipment[];
  sets: SimSet[];
  sources: SimSource[];
  leases: SimLease[];
  proposals: SimProposal[];
  recent_events: SimAuditEvent[];
}

interface RouteContext {
  state: SimulatorState;
  wb: SimWorkbench;
  method: string;
  path: string;
  body: Record<string, unknown>;
  clock: SimulatorClock;
  effects: SimulatorUiEffect[];
  params: readonly string[];
}

interface RouteDef {
  method: string;
  pattern: RegExp;
  handle: (ctx: RouteContext) => Record<string, unknown>;
}

function asSimWorkbench(wb: WorkbenchPayload): SimWorkbench {
  return wb as unknown as SimWorkbench;
}

function createBaseDiagnostics(): DiagnosticsState {
  const generations: GenerationEntry[] = [
    {
      id: 'gen-042',
      created_at: '18:45:10',
      reason: '同步 default 预设至全部 5 个宿主',
      manifest_hash: 'sha256:7b03107d',
    },
    {
      id: 'gen-041',
      created_at: '14:12:04',
      reason: '切换 lean-daily 极简预设 (-1,664t)',
      manifest_hash: 'sha256:51a9c402',
    },
    {
      id: 'gen-040',
      created_at: '昨天',
      reason: '首次扫描并导入本机宿主配置',
      manifest_hash: 'sha256:19e08d11',
    },
  ];
  return { generations, manifest_toml: '' };
}

function createBaseWorkbench(): SimWorkbench {
  const harnessMeta = catalogRegistryFacade.getHarnessMeta();
  const workbench: SimWorkbench = {
    version: 1,
    revision: 'rev-7b03107defa7',
    active_set_id: 'default',
    gateway: {
      enabled: false,
      hotbar: ['codegraph', 'context7', 'plinth'],
      default_lease_ttl_secs: 1800,
    },
    agent_api: {
      enabled: true,
      mode: 'propose_only',
      protected_mcps: ['plinth'],
    },
    guard: {
      running: true,
      paused: false,
      mode: 'auto_heal',
      open_breakers: [],
      total_heals: 3,
    },
    weight: {
      used_tokens: 2946,
      max_tokens: 12000,
      pct: 25,
      tier: 'light',
      equipped_mcps: 7,
      stashed_mcps: 1,
      equipped_skills: 6,
      stashed_skills: 0,
      estimated_tools: 64,
      max_tools_warn: 100,
    },
    chassis: [
      {
        id: 'hashline-guard',
        name: 'hashline-edit-guard',
        detail: '写入前校验行级内容哈希锚点，防止基于陈旧上下文误改代码（0 Token 开销）。',
        locked: true,
      },
      {
        id: 'secret-redactor',
        name: 'env-secret-redactor',
        detail: '拦截明文密钥写入宿主 JSON/TOML 配置文件，强制走系统钥匙串引用。',
        locked: true,
      },
    ],
    harnesses: harnessMeta.map(h => ({
      harness: h.harness,
      intact_count: 13,
      managed_count: 13,
      drifted_count: 0,
      status: 'online',
    })),
    equipment: catalogRegistryFacade.createHealthyEquipment() as SimEquipment[],
    sets: [
      {
        id: 'default',
        label: 'default',
        desc: '日常均衡配置：7 个核心 MCP + 6 个研发工作流 Skill',
        est_tokens: 2946,
        delta_tokens: 0,
        active: true,
        mcps: [
          'codegraph',
          'context7',
          'deepwiki',
          'normify',
          'project_memory',
          'searchcode',
          'plinth',
        ],
        skills: [
          'agent-reach',
          'brainstorming',
          'code-review',
          'systematic-debugging',
          'test-driven-development',
          'verification-before-completion',
        ],
      },
      {
        id: 'lean-daily',
        label: 'lean-daily',
        desc: '极简低熵配置：仅保留代码图谱、文档检索与核心 TDD/校验规范',
        est_tokens: 1282,
        delta_tokens: -1664,
        active: false,
        mcps: ['codegraph', 'context7', 'plinth'],
        skills: ['test-driven-development', 'verification-before-completion'],
      },
      {
        id: 'deep-research',
        label: 'deep-research',
        desc: '深度调研配置：全量开启知识检索与 Playwright 浏览器自动化',
        est_tokens: 3396,
        delta_tokens: 450,
        active: false,
        mcps: [
          'codegraph',
          'context7',
          'deepwiki',
          'normify',
          'project_memory',
          'searchcode',
          'plinth',
          'playwright',
        ],
        skills: [
          'agent-reach',
          'brainstorming',
          'code-review',
          'systematic-debugging',
          'test-driven-development',
          'verification-before-completion',
        ],
      },
    ],
    sources: [
      { id: 'builtin', name: '内置核心库', kind: 'builtin', url: 'builtin://core' },
      { id: 'local-pack', name: '本地工作区', kind: 'local_dir', url: '~/.plinth/skills' },
      {
        id: 'npm-registry',
        name: '社区索引源',
        kind: 'http_json',
        url: 'https://registry.plinth.dev/v1/index.json',
      },
    ],
    leases: [],
    proposals: [],
    recent_events: [
      {
        id: 599,
        ts: '18:51:10.011',
        event_type: '初始化',
        harness: 'all',
        target_path: '/api/v1/workbench',
        detail: '已加载 14 项能力配置 (rev-7b03107d)',
        latency_ms: 8,
        healed: false,
      },
    ],
    latest_snapshot_id: 'gen-042',
  };
  return workbench;
}

function createCrisisEquipment(): [SimEquipment, SimEquipment] {
  const dockerRoot: SimEquipment = {
    id: 'docker_root',
    name: 'docker_privileged',
    kind: 'mcp',
    domain: 'security',
    summary: '检测到宿主机根目录挂载越权 (-v /:/host)，已被安全基线自动隔离。',
    ownership: 'stashed',
    source_id: 'local-pack',
    source_name: '本地工作区',
    weight: { tokens: 480, tools: 14 },
    effects: ['sealed'],
    seal_detail: '已阻断宿主机根目录挂载参数 (-v /:/host)。',
    supply_chain: { pinned: true, warning: null },
    hotbar: false,
    locked: false,
    transport: 'stdio',
    endpoint: 'docker-mcp',
    args: ['--privileged'],
    env_vars: [],
    harnesses: ['codex'],
    health_status: 'unhealthy',
    issues: [],
    tags: ['docker'],
    path: null,
  };
  const braveSearch: SimEquipment = {
    id: 'brave_search',
    name: 'brave_search',
    kind: 'mcp',
    domain: 'research',
    summary: '缺少必需环境变量 BRAVE_API_KEY，启动握手降级。',
    ownership: 'equipped',
    source_id: 'builtin',
    source_name: '内置核心库',
    weight: { tokens: 320, tools: 4 },
    effects: ['missing_env'],
    seal_detail: null,
    supply_chain: { pinned: true, warning: null },
    hotbar: false,
    locked: false,
    transport: 'stdio',
    endpoint: 'npx',
    args: ['-y', '@mcp/brave-search@1.1.0'],
    env_vars: ['BRAVE_API_KEY'],
    harnesses: ['claude', 'codex'],
    health_status: 'degraded',
    issues: [],
    tags: ['search'],
    path: null,
  };
  return [dockerRoot, braveSearch];
}

function createLeasedPostgresEquipment(): SimEquipment {
  return {
    id: 'postgres_mcp',
    name: 'postgres_mcp',
    kind: 'mcp',
    domain: 'engineering',
    summary: '由 claude-code 发起会话级临时租约挂载，到期自动卸载，不改写 env.toml。',
    ownership: 'leased',
    source_id: 'npm-registry',
    source_name: '社区索引源',
    weight: { tokens: 380, tools: 8 },
    effects: [],
    seal_detail: null,
    supply_chain: { pinned: true, warning: null },
    hotbar: true,
    locked: false,
    transport: 'stdio',
    endpoint: 'npx',
    args: ['-y', '@mcp/postgres@0.6.2'],
    env_vars: ['DATABASE_URL'],
    harnesses: ['claude'],
    health_status: 'healthy',
    issues: [],
    tags: ['db'],
    path: null,
  };
}

function syncDerived(workbench: WorkbenchPayload, diagnostics: DiagnosticsState): void {
  workbenchEngineFacade.recomputeWorkbenchDerived(workbench);
  diagnostics.manifest_toml = workbenchEngineFacade.generateManifestToml(workbench);
}

function resetHarnessesOnline(wb: SimWorkbench): void {
  for (const h of wb.harnesses) {
    h.drifted_count = 0;
    h.status = 'online';
  }
}

function pushGeneration(state: SimulatorState, reason: string, clock: SimulatorClock): string {
  const gens = state.diagnostics.generations;
  const num = gens.length > 0 ? parseInt(gens[0].id.replace(/\D+/g, ''), 10) + 1 : 1;
  const id = `gen-${String(num).padStart(3, '0')}`;
  gens.unshift({
    id,
    created_at: clock.formatTimeHHMMSS(),
    reason,
    manifest_hash: clock.nextManifestHash(),
  });
  asSimWorkbench(state.workbench).latest_snapshot_id = id;
  return id;
}

function logAuditEvent(
  state: SimulatorState,
  eventType: string,
  harness: string,
  targetPath: string,
  detail: string,
  latencyMs: number,
  healed: boolean,
  clock: SimulatorClock
): void {
  const wb = asSimWorkbench(state.workbench);
  const events = wb.recent_events ?? (wb.recent_events = []);
  events.unshift({
    id: ++state.eventSeq,
    ts: clock.formatEventTs(),
    event_type: eventType,
    harness,
    target_path: targetPath,
    detail,
    latency_ms: latencyMs,
    healed,
  });
  if (events.length > 40) {
    events.pop();
  }
}

function buildScenarioState(scenarioName: string): ScenarioBuildResult {
  const diagnostics = createBaseDiagnostics();
  const workbench = createBaseWorkbench();
  const outOfSyncPaths: string[] = [];
  const rightOpen = false;
  let drawerOpen = false;
  let forceAllDomain = false;
  let dockEcho = '';

  switch (scenarioName) {
    case 'empty_bare': {
      workbench.equipment = [];
      workbench.latest_snapshot_id = null;
      workbench.guard.total_heals = 0;
      const defaultSet = workbench.sets.find(s => s.id === 'default');
      if (defaultSet) defaultSet.est_tokens = 0;
      diagnostics.generations = [];
      forceAllDomain = true;
      dockEcho = '冷启动待命 · 已检测到本机 ~/.claude.json 与 ~/.codex/config.toml 可一键安全导入';
      break;
    }
    case 'healthy_daily': {
      dockEcho =
        '<span style="color:var(--emerald);">实时连接就绪</span> · 期望态与 5 个宿主实态已字节对齐 · rev-7b03107d';
      break;
    }
    case 'bloat_40x80': {
      workbench.equipment = catalogRegistryFacade.buildBloat40x80Equipment() as SimEquipment[];
      workbench.active_set_id = 'legacy';
      forceAllDomain = true;
      dockEcho =
        '<span style="color:var(--red);">上下文超载 124%</span> · 120 项能力占用 14,820t，建议切换 lean-daily 或开启网关懒加载';
      break;
    }
    case 'drift_breaker_crisis': {
      workbench.guard.open_breakers = ['~/.codex/config.toml'];
      outOfSyncPaths.push('~/.codex/config.toml', '~/.config/antigravity/mcp.json');
      for (const h of workbench.harnesses) {
        if (h.harness === 'codex' || h.harness === 'antigravity') {
          h.status = 'drifted';
        }
      }
      const [dockerRoot, braveSearch] = createCrisisEquipment();
      workbench.equipment.unshift(dockerRoot, braveSearch);
      if (workbench.equipment[4]) {
        workbench.equipment[4].effects = ['corrupted', 'drifted'];
      }
      forceAllDomain = true;
      drawerOpen = true;
      dockEcho =
        '<span style="color:var(--red);">断路器已熔断</span> · 检测到外部插件高频覆写 ~/.codex/config.toml';
      break;
    }
    case 'agent_coop_leases': {
      workbench.gateway.enabled = true;
      workbench.equipment.unshift(createLeasedPostgresEquipment());
      workbench.leases = [
        {
          id: 'lease-pg-01',
          equipment_id: 'postgres_mcp',
          agent: 'claude-code',
          reason: '检查 users_v2 数据表迁移结构',
          ttl_remaining_secs: 23 * 60 + 40,
        },
      ];
      workbench.proposals = [
        {
          id: 'prop-pw-42',
          agent: 'codex',
          action: 'equip',
          target_id: 'playwright',
          summary: '对 PR #42 执行前端视觉回归检查',
          delta_tokens: 450,
          status: 'pending',
        },
      ];
      forceAllDomain = true;
      dockEcho =
        '<span style="color:var(--cyan);">人机协同待命</span> · 1 项临时租约运行中 (23m40s)，1 项 Agent 变更提案待审批';
      break;
    }
    default:
      break;
  }

  syncDerived(workbench, diagnostics);
  return {
    workbench,
    diagnostics,
    outOfSyncPaths,
    rightOpen,
    drawerOpen,
    forceAllDomain,
    dockEcho,
  };
}

function handleEquipmentAction(ctx: RouteContext): Record<string, unknown> {
  const { state, wb, body, clock, effects, params } = ctx;
  const id = params[0];
  const item = wb.equipment.find(e => e.id === id);
  if (!item) return { ok: false, code: 'NOT_FOUND' };

  const action = typeof body.action === 'string' ? body.action : '';

  if (action === 'stash' && item.locked) {
    logAuditEvent(state, '锁定拦截', 'all', id, '403 LOCKED_EQUIPMENT', 2, false, clock);
    effects.push(
      { type: 'sound', soundKind: 'warn' },
      { type: 'toast', message: `${item.name} 为核心控制面通道，已锁定不可停用。`, level: 'warn' },
      { type: 'render_bottom_drawer' }
    );
    return { ok: false, code: 'LOCKED_EQUIPMENT' };
  }

  if (action === 'equip' && !item.supply_chain.pinned && !body.allow_unpinned) {
    logAuditEvent(state, '安全确认', 'all', id, '400 UNPINNED_CONFIRM_REQUIRED', 3, false, clock);
    effects.push(
      { type: 'open_unpinned_modal', item: item as unknown as Record<string, unknown>, body },
      { type: 'render_bottom_drawer' }
    );
    return { ok: false, code: 'UNPINNED_CONFIRM_REQUIRED' };
  }

  if (action === 'equip') {
    if (item.effects.includes('sealed')) {
      effects.push({
        type: 'toast',
        message: '该能力处于安全封存状态，请先点击行内「解封」按钮。',
        level: 'warn',
      });
      return { ok: false, code: 'FORBIDDEN' };
    }
    item.ownership = 'equipped';
    item.health_status = 'healthy';
  } else if (action === 'stash') {
    item.ownership = 'stashed';
    item.health_status = 'disabled';
  } else if (action === 'unseal') {
    item.effects = item.effects.filter(ef => !UNSEAL_CLEAR_EFFECTS.has(ef));
    item.seal_detail = null;
    item.health_status = 'healthy';
  } else if (action === 'toggle_hotbar') {
    item.hotbar = !item.hotbar;
  }

  if (Array.isArray(body.harnesses)) {
    item.harnesses = body.harnesses as string[];
  }

  const paths = catalogRegistryFacade.harnessPathsFromNames(
    item.harnesses.length ? item.harnesses : ['claude']
  );
  for (const p of paths) state.outOfSyncPaths.add(p);

  wb.revision = clock.nextRevision();
  syncDerived(wb, state.diagnostics);

  const actLabel = EQUIPMENT_ACTION_LABELS[action] || action;
  logAuditEvent(
    state,
    actLabel,
    item.harnesses[0] || 'all',
    paths.join(','),
    `${item.name} ${actLabel} (${wb.revision.slice(0, 10)})`,
    8,
    false,
    clock
  );
  effects.push({
    type: 'dock_echo',
    message: `<span style="color:var(--emerald);">实时回显</span> · ${item.name} ${actLabel}，待同步 ${state.outOfSyncPaths.size} 个宿主文件 · <strong style="color:#fff;">${wb.revision.slice(0, 10)}</strong>`,
  });

  return {
    ok: true,
    command: `equipment.${action}`,
    snapshot_id: wb.latest_snapshot_id,
    workbench: wb,
  };
}

function handleApplySet(ctx: RouteContext): Record<string, unknown> {
  const { state, wb, clock, effects, params } = ctx;
  const setId = params[0];
  const targetSet = wb.sets.find(s => s.id === setId);
  if (!targetSet) return { ok: false };

  if (wb.equipment.length > 25) {
    wb.equipment = catalogRegistryFacade.createHealthyEquipment() as SimEquipment[];
  }

  const allowed = new Set([...targetSet.mcps, ...targetSet.skills, 'plinth']);
  for (const item of wb.equipment) {
    if (item.locked) continue;
    item.ownership = allowed.has(item.id) ? 'equipped' : 'stashed';
    item.health_status = item.ownership === 'equipped' ? 'healthy' : 'disabled';
  }

  wb.active_set_id = setId;
  wb.revision = clock.nextRevision();
  const snapId = pushGeneration(state, `切换预设 ${setId}`, clock);
  state.outOfSyncPaths.clear();
  syncDerived(wb, state.diagnostics);

  logAuditEvent(
    state,
    '切换预设',
    'all',
    '5 个宿主',
    `已激活 ${setId} 并保存快照 ${snapId}`,
    13,
    true,
    clock
  );
  effects.push({
    type: 'dock_echo',
    message: `<span style="color:var(--emerald);">预设已生效</span> · 当前为 ${setId}，已自动创建快照 <strong style="color:#fff;">${snapId}</strong>`,
  });

  return { ok: true, snapshot_id: snapId, workbench: wb };
}

function handleGatewayUpdate(ctx: RouteContext): Record<string, unknown> {
  const { state, wb, body, clock, effects } = ctx;

  if (typeof body.enabled === 'boolean') {
    wb.gateway.enabled = body.enabled;
  }
  if (typeof body.default_lease_ttl_secs === 'number') {
    wb.gateway.default_lease_ttl_secs = body.default_lease_ttl_secs;
  }

  wb.revision = clock.nextRevision();
  syncDerived(wb, state.diagnostics);

  const ttlMins = Math.round(wb.gateway.default_lease_ttl_secs / 60);
  logAuditEvent(
    state,
    '网关策略',
    'all',
    'gateway',
    `网关=${wb.gateway.enabled ? '开' : '关'} · 默认租约 ${ttlMins}m`,
    6,
    false,
    clock
  );
  effects.push({
    type: 'dock_echo',
    message: `<span style="color:var(--cyan);">网关路由</span> · 懒加载${wb.gateway.enabled ? '已开启' : '已关闭'}，默认租约 ${ttlMins} 分钟`,
  });

  return { ok: true, workbench: wb };
}

function handleGuardAction(ctx: RouteContext): Record<string, unknown> {
  const { state, wb, clock, effects, params } = ctx;
  const action = params[0];

  if (action === 'pause') {
    wb.guard.paused = true;
  } else if (action === 'resume') {
    wb.guard.paused = false;
  } else if (action === 'reset_breakers') {
    wb.guard.open_breakers = [];
    wb.guard.paused = false;
    wb.guard.total_heals += 2;
    resetHarnessesOnline(wb);
    for (const item of wb.equipment) {
      item.effects = item.effects.filter(ef => ef !== 'drifted' && ef !== 'corrupted');
    }
    state.outOfSyncPaths.clear();
  }

  logAuditEvent(
    state,
    '守护状态',
    'all',
    'guard',
    `执行 ${action} 完成`,
    5,
    action === 'reset_breakers',
    clock
  );
  const label =
    action === 'reset_breakers' ? '熔断复位与自愈' : action === 'pause' ? '暂停' : '恢复';
  effects.push({
    type: 'dock_echo',
    message: `<span style="color:var(--emerald);">防漂移守护</span> · 已完成 ${label}`,
  });

  return { ok: true, workbench: wb };
}

function handleApplySync(ctx: RouteContext): Record<string, unknown> {
  const { state, wb, clock, effects } = ctx;
  const count = state.outOfSyncPaths.size || 5;
  const snapId = pushGeneration(state, `原子写入同步 (${count} 个宿主文件)`, clock);

  resetHarnessesOnline(wb);
  wb.guard.open_breakers = [];
  state.outOfSyncPaths.clear();

  logAuditEvent(
    state,
    '写入同步',
    'all',
    `${count} files`,
    `已创建快照 ${snapId} 并投影至 ${count} 个宿主`,
    12,
    true,
    clock
  );
  effects.push({
    type: 'dock_echo',
    message: `<span style="color:var(--emerald);">同步完成</span> · 已自动备份快照 <strong style="color:#fff;">${snapId}</strong>，${count} 个宿主配置全部对齐`,
  });

  return { ok: true, snapshot_id: snapId, workbench: wb };
}

function handleRollback(ctx: RouteContext): Record<string, unknown> {
  const { state, wb, body, clock, effects } = ctx;
  const targetSnap =
    (typeof body.snapshot_id === 'string' && body.snapshot_id) ||
    wb.latest_snapshot_id ||
    'gen-042';

  if (body.dry_run) {
    effects.push({
      type: 'toast',
      message: `预检通过：回档至 ${targetSnap} 将无损还原 5 个宿主配置文件。`,
      level: 'ok',
    });
    return { ok: true, snapshot_id: targetSnap, workbench: wb };
  }

  wb.equipment = catalogRegistryFacade.createHealthyEquipment() as SimEquipment[];
  wb.guard.open_breakers = [];
  wb.guard.paused = false;
  resetHarnessesOnline(wb);
  wb.revision = clock.nextRevision();
  wb.latest_snapshot_id = targetSnap;
  state.outOfSyncPaths.clear();
  syncDerived(wb, state.diagnostics);

  logAuditEvent(
    state,
    '无损回档',
    'all',
    targetSnap,
    `8ms 内还原快照 ${targetSnap}`,
    8,
    true,
    clock
  );
  effects.push({
    type: 'dock_echo',
    message: `<span style="color:var(--emerald);">回档成功</span> · 已在 8ms 内无损恢复至快照 <strong style="color:#fff;">${targetSnap}</strong>`,
  });

  return { ok: true, snapshot_id: targetSnap, workbench: wb };
}

function handleGenerationsGc(ctx: RouteContext): Record<string, unknown> {
  const { state, wb, effects } = ctx;
  const before = state.diagnostics.generations.length;
  state.diagnostics.generations = state.diagnostics.generations.slice(0, 2);
  const removed = Math.max(0, before - state.diagnostics.generations.length);

  effects.push({
    type: 'toast',
    message: `已清理 ${removed} 个旧快照，保留最近 2 个安全点。`,
    level: 'ok',
  });
  return { ok: true, workbench: wb };
}

function handleProposalDecision(ctx: RouteContext): Record<string, unknown> {
  const { state, wb, clock, params } = ctx;
  const [propId, decision] = params;
  const prop = wb.proposals.find(p => p.id === propId);
  if (!prop) return { ok: false };

  if (decision === 'approve') {
    const target = wb.equipment.find(e => e.id === prop.target_id);
    if (target) {
      target.ownership = 'equipped';
      target.supply_chain.pinned = true;
      target.effects = target.effects.filter(ef => ef !== 'unpinned');
    }
    wb.revision = clock.nextRevision();
    pushGeneration(state, `批准 ${prop.agent} 提案 (${prop.target_id})`, clock);
  }

  wb.proposals = wb.proposals.filter(p => p.id !== propId);
  syncDerived(wb, state.diagnostics);
  logAuditEvent(
    state,
    decision === 'approve' ? '批准提案' : '拒绝提案',
    prop.agent,
    prop.target_id,
    `${prop.agent} 请求 ${prop.target_id}`,
    10,
    true,
    clock
  );

  return { ok: true, workbench: wb };
}

function handleLeaseMutation(ctx: RouteContext): Record<string, unknown> {
  const { state, wb, method, path, clock, params } = ctx;
  const leaseId = params[0];
  const isPromote = method === 'POST' && path.endsWith('/promote');
  const idx = wb.leases.findIndex(l => l.id === leaseId);
  if (idx < 0) return { ok: false };

  const [lease] = wb.leases.splice(idx, 1);

  if (isPromote) {
    const target = wb.equipment.find(e => e.id === lease.equipment_id);
    if (target) target.ownership = 'equipped';
    wb.revision = clock.nextRevision();
    pushGeneration(state, `租约转正 (${lease.equipment_id})`, clock);
  } else {
    wb.equipment = wb.equipment.filter(e => e.id !== lease.equipment_id);
  }

  syncDerived(wb, state.diagnostics);
  logAuditEvent(
    state,
    isPromote ? '租约转正' : '撤销租约',
    lease.agent,
    lease.equipment_id,
    `${lease.equipment_id}`,
    8,
    true,
    clock
  );

  return { ok: true, workbench: wb };
}

function handlePutManifestToml(ctx: RouteContext): Record<string, unknown> {
  const { state, wb, body, clock } = ctx;
  const toml = typeof body.toml === 'string' ? body.toml : '';

  if (!toml || SECRET_KEY_RE.test(toml) || !toml.includes('active_profile')) {
    return {
      ok: false,
      code: 'VALIDATION_FAILED',
      message: '检测到明文 API Key (sk-...) 或缺少 active_profile 字段，已阻止写入。',
    };
  }

  state.diagnostics.manifest_toml = toml;
  wb.revision = clock.nextRevision();
  const snapId = pushGeneration(state, '保存并投影原始 env.toml', clock);
  state.outOfSyncPaths.clear();

  return { ok: true, snapshot_id: snapId, workbench: wb };
}

function handleAddSource(ctx: RouteContext): Record<string, unknown> {
  const { wb, body, clock } = ctx;

  wb.sources.push({
    id: body.id as string,
    name: body.name as string,
    kind: 'http_json',
    url: body.url as string,
    enabled: true,
    item_count: 14,
    status: 'online',
  });
  wb.revision = clock.nextRevision();

  return { ok: true, workbench: wb };
}

function handleDeleteSource(ctx: RouteContext): Record<string, unknown> {
  const { wb, params } = ctx;
  const sid = params[0];
  wb.sources = wb.sources.filter(s => s.id !== sid);
  return { ok: true, workbench: wb };
}

const ROUTES: readonly RouteDef[] = [
  { method: 'POST', pattern: /^\/api\/v1\/equipment\/([^/]+)$/, handle: handleEquipmentAction },
  { method: 'POST', pattern: /^\/api\/v1\/sets\/([^/]+)\/apply$/, handle: handleApplySet },
  { method: 'POST', pattern: /^\/api\/v1\/gateway$/, handle: handleGatewayUpdate },
  { method: 'POST', pattern: /^\/api\/v1\/guard\/([^/]+)$/, handle: handleGuardAction },
  { method: 'POST', pattern: /^\/api\/v1\/apply$/, handle: handleApplySync },
  { method: 'POST', pattern: /^\/api\/v1\/generations\/rollback$/, handle: handleRollback },
  { method: 'POST', pattern: /^\/api\/v1\/generations\/gc$/, handle: handleGenerationsGc },
  {
    method: 'POST',
    pattern: /^\/api\/v1\/proposals\/([^/]+)\/([^/]+)$/,
    handle: handleProposalDecision,
  },
  {
    method: 'POST',
    pattern: /^\/api\/v1\/leases\/([^/]+)\/promote$/,
    handle: handleLeaseMutation,
  },
  { method: 'DELETE', pattern: /^\/api\/v1\/leases\/([^/]+)$/, handle: handleLeaseMutation },
  { method: 'PUT', pattern: /^\/api\/v1\/manifest\/toml$/, handle: handlePutManifestToml },
  { method: 'POST', pattern: /^\/api\/v1\/sources$/, handle: handleAddSource },
  { method: 'DELETE', pattern: /^\/api\/v1\/sources\/([^/]+)$/, handle: handleDeleteSource },
];

function dispatchApiV1(
  state: SimulatorState,
  method: string,
  path: string,
  body: Record<string, unknown> | null,
  clock: SimulatorClock
): SimulatorDispatchResult {
  const wb = asSimWorkbench(state.workbench);
  const payload = body ?? {};
  const effects: SimulatorUiEffect[] = [];

  state.wireStats.calls += 1;
  state.wireStats.lastRoute = `${method} ${path}`;

  const expectedRevision = payload.expected_revision;
  if (expectedRevision) {
    state.wireStats.revChecked += 1;
    if (expectedRevision !== wb.revision) {
      const err = {
        ok: false as const,
        code: 'REVISION_CONFLICT',
        message: `预期版本 ${String(expectedRevision)}，当前磁盘最新为 ${wb.revision}`,
        retryable: true,
        current_revision: wb.revision,
      };
      state.conflictError = err;
      logAuditEvent(
        state,
        '版本冲突',
        'all',
        'env.toml',
        `${method} ${path} -> 409 REVISION_CONFLICT`,
        3,
        false,
        clock
      );
      effects.push({ type: 'render_all' });
      return { response: err, effects };
    }
  }

  for (const route of ROUTES) {
    if (route.method !== method) continue;
    const match = route.pattern.exec(path);
    if (!match) continue;
    const response = route.handle({
      state,
      wb,
      method,
      path,
      body: payload,
      clock,
      effects,
      params: match.slice(1),
    });
    return { response, effects };
  }

  return { response: { ok: false }, effects };
}

export function createCandidateSimulatorEngine(): SimulatorEngine {
  return {
    buildScenarioState,
    pushGeneration,
    logAuditEvent,
    dispatchApiV1,
  };
}

export const candidateSimulatorEngine: SimulatorEngine = createCandidateSimulatorEngine();
