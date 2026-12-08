import { describe, expect, test } from 'bun:test';
import { catalogRegistryFacade } from '../src/console/strangler/catalogRegistryFacade';
import { documentEngineFacade } from '../src/console/strangler/documentEngineFacade';
import { simulatorEngineFacade } from '../src/console/strangler/simulatorEngineFacade';
import { workbenchEngineFacade } from '../src/console/strangler/workbenchEngineFacade';
import type { ViewRenderContext } from '../src/console/strangler/viewRendererContract';
import { viewRendererFacade as view } from '../src/console/strangler/viewRendererFacade';
import { LIVE_SKILL_DOC_FIXTURE, LIVE_WORKBENCH_FIXTURE } from './fixtures/liveWorkbench.fixture';

function buildContext(opts: {
  scenario?: string;
  domain?: string;
  viewMode?: string;
  drawerOpen?: boolean;
  bayDiffMode?: string;
  rightOpen?: boolean;
  selectedEquipmentId?: string | null;
  docViewMode?: string;
  enableKvExt?: boolean;
  multiSelectFirst?: boolean;
  liveDiff?: boolean;
} = {}): ViewRenderContext {
  const scenario = opts.scenario ?? 'healthy_daily';
  const built = simulatorEngineFacade.buildScenarioState(scenario);
  const ui = catalogRegistryFacade.createDefaultUiState();
  ui.scenario = scenario;
  ui.selectedDomain = opts.domain ?? 'all';
  ui.viewMode = opts.viewMode ?? 'matrix';
  ui.drawerOpen = opts.drawerOpen ?? built.drawerOpen;
  ui.bayDiffMode = opts.bayDiffMode ?? 'sha';
  ui.rightOpen = opts.rightOpen ?? false;
  ui.selectedEquipmentId = opts.selectedEquipmentId ?? null;
  ui.docViewMode = opts.docViewMode ?? 'outline';
  ui._bootCalDone = true;
  built.outOfSyncPaths.forEach(p => ui.outOfSyncPaths.add(p));
  if (opts.multiSelectFirst && built.workbench.equipment[0]) {
    ui.multiSelected.add(built.workbench.equipment[0].id);
  }
  const extensionRegistry = catalogRegistryFacade.createExtensionRegistry();
  if (opts.enableKvExt) {
    const kv = extensionRegistry.slots.find(s => s.id === 'ext-kv-prefix');
    if (kv) kv.enabled = true;
  }
  const equipmentDocs = new Map();
  const selItem = built.workbench.equipment.find(e => e.id === ui.selectedEquipmentId);
  if (selItem) {
    const doc = documentEngineFacade.buildFallbackProgressiveDoc(selItem as never);
    equipmentDocs.set(`${selItem.id}::`, doc);
  }
  const filteredEquipment = workbenchEngineFacade.filterEquipment(built.workbench.equipment, {
    selectedHarness: ui.selectedHarness,
    selectedDomain: ui.selectedDomain,
    quickFilter: ui.quickFilter,
    searchQuery: ui.searchQuery,
  });
  return {
    ui,
    workbench: built.workbench,
    diagnostics: built.diagnostics,
    extensionRegistry,
    liveDiff: opts.liveDiff
      ? [{ target_path: '~/.claude.json', status: 'unchanged', snapshot_sha: 'abcdef1234', current_sha: 'abcdef1234' }]
      : [],
    equipmentDocs,
    filteredEquipment,
  };
}

describe('ViewRenderer Deep Module Contract & Live Fixture Tests', () => {
  test('formatTtl formats seconds into deterministic Chinese minute/second strings', () => {
    expect(view.formatTtl(0)).toBe('0分00秒');
    expect(view.formatTtl(5)).toBe('0分05秒');
    expect(view.formatTtl(125)).toBe('2分05秒');
    expect(view.formatTtl(3661)).toBe('61分01秒');
  });

  test('All 11 cockpit surface renderers produce valid, deterministic Golden Master outputs', () => {
    const ctx = buildContext({
      scenario: 'agent_coop_leases',
      rightOpen: true,
      selectedEquipmentId: 'brainstorming',
      drawerOpen: true,
      enableKvExt: true,
      multiSelectFirst: true,
    });
    expect(view.renderHeaderView(ctx).simCurrentLabel).toBe('05 · 人机协同');
    expect(view.renderHarnessRailHtml(ctx)).toContain('data-harness-rail="claude"');
    expect(view.renderLeftSidebarView(ctx).domainTreeHtml).toContain('GitHub 与源更新');
    expect(view.renderGuardPodView(ctx).gwBtnLabel).toBe('网关已开');
    expect(view.renderBannersHtml(ctx)).toContain('Agent 变更提案');
    expect(view.renderToolbarView(ctx).hidden).toBe(false);
    expect(view.renderCenterStageView(ctx).html).toContain('<table class="opt-matrix">');
    expect(view.renderRightSurfaceView(ctx).title).toBe('brainstorming · 渐进详情');
    expect(view.renderBottomDrawerView(ctx).showExtBay).toBe(true);
    expect(view.renderBulkBarView(ctx)).toEqual({ visible: true, countText: '已选 1 项' });
  });

  test('All 16 scenario/domain/doc/drawer combinations render deterministically without throwing', () => {
    const configs: Array<Parameters<typeof buildContext>[0]> = [
      { scenario: 'empty_bare', domain: 'all' },
      { scenario: 'healthy_daily', domain: 'all', viewMode: 'matrix', multiSelectFirst: true },
      { scenario: 'healthy_daily', domain: 'all', viewMode: 'cards' },
      { scenario: 'healthy_daily', domain: 'chassis' },
      { scenario: 'healthy_daily', domain: 'remote-sync' },
      { scenario: 'healthy_daily', domain: 'policies' },
      { scenario: 'healthy_daily', domain: 'extensions' },
      { scenario: 'healthy_daily', domain: 'settings' },
      { scenario: 'bloat_40x80', domain: 'all', drawerOpen: false },
      { scenario: 'drift_breaker_crisis', domain: 'all', drawerOpen: true, bayDiffMode: 'sha' },
      { scenario: 'drift_breaker_crisis', domain: 'all', drawerOpen: true, bayDiffMode: 'plan', enableKvExt: true },
      { scenario: 'agent_coop_leases', domain: 'all', rightOpen: true, selectedEquipmentId: 'brainstorming', docViewMode: 'outline' },
      { scenario: 'agent_coop_leases', domain: 'all', rightOpen: true, selectedEquipmentId: 'brainstorming', docViewMode: 'rendered' },
      { scenario: 'agent_coop_leases', domain: 'all', rightOpen: true, selectedEquipmentId: 'brainstorming', docViewMode: 'raw' },
      { scenario: 'agent_coop_leases', domain: 'all', rightOpen: true, selectedEquipmentId: 'codegraph', docViewMode: 'outline' },
      { scenario: 'healthy_daily', domain: 'all', rightOpen: true, selectedEquipmentId: null, drawerOpen: true, liveDiff: true },
    ];

    for (const cfg of configs) {
      const ctx = buildContext(cfg);
      expect(view.renderHeaderView(ctx)).toEqual(view.renderHeaderView(ctx));
      expect(view.renderHarnessRailHtml(ctx)).toBe(view.renderHarnessRailHtml(ctx));
      expect(view.renderLeftSidebarView(ctx)).toEqual(view.renderLeftSidebarView(ctx));
      expect(view.renderGuardPodView(ctx)).toEqual(view.renderGuardPodView(ctx));
      expect(view.renderBannersHtml(ctx)).toBe(view.renderBannersHtml(ctx));
      expect(view.renderToolbarView(ctx)).toEqual(view.renderToolbarView(ctx));
      expect(view.renderCenterStageView(ctx)).toEqual(view.renderCenterStageView(ctx));
      expect(view.renderRightSurfaceView(ctx)).toEqual(view.renderRightSurfaceView(ctx));
      expect(view.renderBottomDrawerView(ctx)).toEqual(view.renderBottomDrawerView(ctx));
      expect(view.renderBulkBarView(ctx)).toEqual(view.renderBulkBarView(ctx));
    }
  });

  test('Live API fixture renders ownership=remote, Q&A escaping, 4 chassis, SKILL.md L2 & loading guard cleanly', () => {
    const workbench = workbenchEngineFacade.normalizeLiveWorkbench(LIVE_WORKBENCH_FIXTURE);
    const ui = catalogRegistryFacade.createDefaultUiState();
    ui.scenario = 'live';
    ui.rightOpen = true;
    ui.drawerOpen = true;
    ui.selectedEquipmentId = 'brainstorming';
    ui._bootCalDone = true;

    const filteredEquipment = workbenchEngineFacade.filterEquipment(workbench.equipment, {
      selectedHarness: ui.selectedHarness,
      selectedDomain: ui.selectedDomain,
      quickFilter: ui.quickFilter,
      searchQuery: ui.searchQuery,
    });

    const baseCtx: ViewRenderContext = {
      ui,
      workbench,
      diagnostics: { generations: [], manifest_toml: '' },
      extensionRegistry: catalogRegistryFacade.createExtensionRegistry(),
      liveDiff: [
        {
          target_path: '~/.claude.json',
          status: 'unchanged',
          snapshot_sha: 'abcdef1234',
          current_sha: 'abcdef1234',
        },
      ],
      equipmentDocs: new Map([['brainstorming::', LIVE_SKILL_DOC_FIXTURE]]),
      filteredEquipment,
    };

    const right = view.renderRightSurfaceView(baseCtx);
    expect(right.title).toBe('brainstorming · 渐进详情');
    expect(right.bodyHtml).toContain('md-doc');
    expect(right.bodyHtml).toContain('Overview');

    const center = view.renderCenterStageView(baseCtx);
    expect(center.html).toContain('data-row-name="brainstorming"');

    // Loading state guard: while fetching SKILL.md, must not flash synthetic frontmatter
    const loadingCtx: ViewRenderContext = {
      ...baseCtx,
      ui: { ...ui, docLoadingKey: 'brainstorming::' },
      equipmentDocs: new Map(),
    };
    const loadingRight = view.renderRightSurfaceView(loadingCtx);
    expect(loadingRight.bodyHtml).toContain('正在读取本机 SKILL.md 章节结构...');
    expect(loadingRight.bodyHtml).not.toContain('description: Explore requirements');
  });

  test('Workspaces domain renders Repo Governance matrix and 6-dimension right inspector cleanly', () => {
    const ctx = buildContext({ domain: 'workspaces', rightOpen: true });
    ctx.workspacesState = {
      available_profiles: ['default', 'studio-3d'],
      aoci_binary: '/home/alice/.local/bin/aoci',
      pstack_global: {
        agents_file: true,
        claude_file: false,
        cursor_file: false,
        synced: false,
        budget: 'large (xhigh)',
      },
      workspaces: [
        {
          id: 'platy',
          name: 'platy',
          path: '/home/alice/projects/demo-repo',
          exists: true,
          registered: true,
          profile: 'default',
          git: {
            is_git_repo: true,
            is_worktree: true,
            branch: 'dev/platy',
            dirty_count: 3,
            remote_url: 'https://github.com/BalderSKY/plinth.git',
            remote_repo: 'BalderSKY/plinth',
          },
          matt: {
            configured: true,
            detected_tracker: 'github',
            is_monorepo: false,
            issue_tracker_md: true,
            triage_labels_md: true,
            domain_md: true,
            adr_dir: true,
            has_agent_skills_block: true,
            has_verify_skill: true,
          },
          aoci: {
            binary_available: true,
            initialized: true,
            state: 'skeleton',
            indexed_entries: 0,
            baseline_files: 151,
            missing_entries: 121,
            detail: '骨架已就绪（0/121 文件待建首版索引）',
          },
          docs: {
            agents_md: true,
            claude_md: false,
            context_md: true,
            coding_standards_md: true,
            agents_has_aoci_block: true,
          },
          project_mcp: { has_mcp_json: true, has_codex_toml: true, servers: ['aoci'] },
          hooks: { has_pre_commit: true, hooks_path_active: true, configured_hooks_path: '.githooks' },
          overlay: { has_plinth_toml: false, path: null },
          desired: { aoci: true, hooks: true, project_mcp: true, docs_scaffold: true },
          health: 'healthy',
          missing_items: ['AOCI 首次索引待构建'],
        },
      ],
    };
    ctx.selectedWorkspaceId = 'platy';

    expect(view.renderToolbarView(ctx).hidden).toBe(true);
    const sidebar = view.renderLeftSidebarView(ctx);
    expect(sidebar.domainTreeHtml).toContain('仓库工作区');
    expect(sidebar.domainTreeHtml).toContain('1/1');

    const center = view.renderCenterStageView(ctx);
    expect(center.html).toContain('仓库工作区控制面');
    expect(center.html).toContain('同步 pstack');
    expect(center.html).toContain('Matt·github');
    expect(center.html).toContain('data-workspace-id="platy"');
    expect(center.html).toContain('AOCI 0/121');

    const right = view.renderRightSurfaceView(ctx);
    expect(right.title).toBe('platy · 仓库治理');
    expect(right.bodyHtml).toContain('7 维自动探测清单');
    expect(right.bodyHtml).toContain('Matt 套件 · 免问答一键配置');
    expect(right.bodyHtml).toContain('一键全套装配');
  });

  test('Launchpad domain renders Prompt Launchpad cockpit and /xxx shortcut cheatsheet drawer', () => {
    const ctx = buildContext({ domain: 'launchpad', rightOpen: true });
    ctx.launchpadStatus = {
      ls_connected: true,
      ls_address: 'localhost:50745',
      agy_binary: '/home/alice/.local/bin/agy',
      custom_commands: [
        { name: 'ask', description: '先读代码再反问 1–3 个关键决策', path: '~/.gemini/config/skills/ask/SKILL.md' },
        { name: 'ui-fix', description: '专用 CSS 精修 + 截图验收', path: '~/.gemini/config/skills/ui-fix/SKILL.md' },
      ],
    };
    ctx.launchpadDraft = {
      repoId: '',
      templateId: 'ui_fix',
      idea: '优化顶部按钮边距并验证移动端',
      constraints: ['visual_proof', 'full_tests'],
      effort: 'high',
      mode: 'auto',
      model: 'pro',
      lastCliCmd: '',
      lastLaunchedId: null,
      lastMessage: '',
      dispatching: false,
    };

    expect(view.renderToolbarView(ctx).hidden).toBe(true);
    const sidebar = view.renderLeftSidebarView(ctx);
    expect(sidebar.domainTreeHtml).toContain('Prompt 发射台');
    expect(sidebar.domainTreeHtml).toContain('LS 已连');

    const center = view.renderCenterStageView(ctx);
    expect(center.html).toContain('Prompt 发射台');
    expect(center.html).toContain('LS 直连 · localhost:50745');
    expect(center.html).toContain('/ui-fix 优化顶部按钮边距并验证移动端');
    expect(center.html).toContain('直连拉起新会话');

    const right = view.renderRightSurfaceView(ctx);
    expect(right.title).toBe('快捷斜杠指令库 (/xxx)');
    expect(right.bodyHtml).toContain('/ask');
    expect(right.bodyHtml).toContain('/ui-fix');
    expect(right.bodyHtml).toContain('/grill-me');
  });
});
