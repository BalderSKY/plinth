import { describe, expect, test } from 'bun:test';
import type {
  EquipmentFilterCriteria,
  EquipmentRecord,
  WorkbenchPayload,
} from '../src/console/strangler/workbenchEngineContract';
import { workbenchEngineFacade as engine } from '../src/console/strangler/workbenchEngineFacade';

function createRng(seed: number): () => number {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = Math.imul(state ^ (state >>> 15), 1 | state);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

function pick<T>(rng: () => number, items: readonly T[]): T {
  return items[Math.floor(rng() * items.length)]!;
}

function intRange(rng: () => number, min: number, max: number): number {
  return min + Math.floor(rng() * (max - min + 1));
}

const HARNESSES = ['claude', 'codex', 'antigravity', 'omp', 'pi'] as const;
const KINDS = ['mcp', 'skill', 'custom'] as const;
const OWNERSHIPS = ['equipped', 'leased', 'stashed'] as const;
const EFFECTS_POOL = ['locked', 'unpinned', 'missing_env', 'sealed', 'corrupted', 'drifted'] as const;
const DOMAINS = ['all', 'mcp', 'skill', 'warehouse', 'settings'] as const;
const QUICK_FILTERS = ['all', 'active', 'hotbar', 'issues'] as const;
const SEARCH_TERMS = ['', 'mcp', 'SKILL', 'env', 'brain', '中文', 'sealed', 'nonexistent'] as const;

function randomEquipment(rng: () => number, index: number): EquipmentRecord {
  const harnesses = HARNESSES.filter(() => rng() > 0.45);
  const effects = EFFECTS_POOL.filter(() => rng() > 0.72);
  const zh = rng() > 0.7 ? ' 中文摘要' : '';
  return {
    id: `cap_${index}`,
    name: rng() > 0.5 ? `BrainTool-${index}` : `SkillNode_${index}`,
    kind: pick(rng, KINDS),
    summary: `Capability ${index} summary${zh}`,
    ownership: pick(rng, OWNERSHIPS),
    hotbar: rng() > 0.75,
    harnesses: [...harnesses],
    effects: [...effects],
    weight: {
      tokens: pick(rng, [0, 1, 3, 7, 10, 33, 67, 180, 350, 450, 850, 1400]),
      tools: intRange(rng, 0, 25),
    },
  };
}

function randomWorkbench(rng: () => number, caseIdx: number): WorkbenchPayload {
  const eqCount = intRange(rng, 0, 16);
  const equipment = Array.from({ length: eqCount }, (_, i) => randomEquipment(rng, i));
  const setCount = intRange(rng, 0, 4);
  const sets = Array.from({ length: setCount }, (_, i) => ({
    id: `set_${i}`,
    name: rng() > 0.3 ? `SetName ${i}` : undefined,
    label: rng() > 0.5 ? `SetLabel ${i}` : undefined,
    summary: rng() > 0.4 ? `SetSummary ${i}` : undefined,
    desc: rng() > 0.6 ? `SetDesc ${i}` : undefined,
    est_tokens: intRange(rng, 0, 15000),
  }));
  const eventCount = intRange(rng, 0, 4);
  const recent_events = Array.from({ length: eventCount }, (_, i) => ({
    ts: pick(rng, [
      '2026-12-07T03:50:21.746264Z',
      '12:34:56',
      '',
      undefined,
      `2026-01-01T0${i}:10:00.123Z`,
    ]),
    detail: `ev-${i}`,
  }));
  const maxTokens = pick(rng, [0, 500, 1000, 4000, 12000]);
  const usedTokens = intRange(rng, 0, 6000);
  return {
    revision: `rev-${caseIdx.toString(16)}`,
    active_set_id: sets[0]?.id ?? 'default',
    equipment,
    weight: {
      used_tokens: usedTokens,
      max_tokens: maxTokens,
      pct: 0,
      tier: 'light',
      equipped_mcps: 0,
      stashed_mcps: 0,
      equipped_skills: 0,
      stashed_skills: 0,
      estimated_tools: 0,
      max_tools_warn: 100,
    },
    gateway: {
      enabled: rng() > 0.5,
      default_lease_ttl_secs: pick(rng, [300, 900, 1800]),
      hotbar: [],
    },
    agent_api: {
      mode: pick(rng, ['propose_only', 'direct_apply']),
      protected_mcps: rng() > 0.5 ? ['plinth'] : ['plinth', 'context7'],
    },
    sets,
    recent_events,
  };
}

function randomCriteria(rng: () => number): EquipmentFilterCriteria {
  return {
    selectedHarness: pick(rng, ['ALL', ...HARNESSES]),
    selectedDomain: pick(rng, DOMAINS),
    quickFilter: pick(rng, QUICK_FILTERS),
    searchQuery: pick(rng, SEARCH_TERMS),
  };
}

function buildGoldenFixtures(): WorkbenchPayload {
  return {
    revision: 'rev-golden01',
    active_set_id: 'lean-daily',
    equipment: [
      {
        id: 'plinth',
        name: 'Plinth Core',
        kind: 'mcp',
        summary: 'Control plane introspection',
        ownership: 'equipped',
        hotbar: true,
        harnesses: ['claude', 'codex', 'omp'],
        effects: ['locked'],
        weight: { tokens: 350, tools: 12 },
      },
      {
        id: 'codegraph',
        name: 'CodeGraph',
        kind: 'mcp',
        summary: 'AST semantic index',
        ownership: 'equipped',
        hotbar: false,
        harnesses: ['claude', 'codex'],
        effects: ['missing_env'],
        weight: { tokens: 450, tools: 8 },
      },
      {
        id: 'postgres_mcp',
        name: 'Postgres',
        kind: 'mcp',
        summary: 'Temporary DB lease',
        ownership: 'leased',
        hotbar: false,
        harnesses: ['claude'],
        effects: [],
        weight: { tokens: 320, tools: 5 },
      },
      {
        id: 'playwright',
        name: 'Playwright',
        kind: 'mcp',
        summary: 'Browser automation',
        ownership: 'stashed',
        hotbar: false,
        harnesses: ['omp'],
        effects: ['unpinned'],
        weight: { tokens: 850, tools: 20 },
      },
      {
        id: 'brainstorming',
        name: 'brainstorming',
        kind: 'skill',
        summary: 'Design workflow 渐进式探索',
        ownership: 'equipped',
        hotbar: false,
        harnesses: ['claude', 'codex', 'omp', 'pi'],
        effects: [],
        weight: { tokens: 67, tools: 0 },
      },
      {
        id: 'archived_skill',
        name: 'Worldbook',
        kind: 'skill',
        summary: 'Archived creative skill',
        ownership: 'stashed',
        hotbar: false,
        harnesses: [],
        effects: ['sealed'],
        weight: { tokens: 900, tools: 0 },
      },
    ],
    weight: {
      used_tokens: 0,
      max_tokens: 1000,
      pct: 0,
      tier: 'light',
      equipped_mcps: 0,
      stashed_mcps: 0,
      equipped_skills: 0,
      stashed_skills: 0,
      estimated_tools: 0,
      max_tools_warn: 100,
    },
    gateway: {
      enabled: true,
      default_lease_ttl_secs: 1800,
      hotbar: [],
    },
    agent_api: {
      mode: 'direct_apply',
      protected_mcps: ['plinth'],
    },
    sets: [
      { id: 'lean-daily', name: 'Lean Daily', summary: 'Minimal daily profile', est_tokens: 1200 },
      { id: 'full-stack', label: 'Full Stack', desc: 'Heavy profile', est_tokens: 3500 },
    ],
    recent_events: [
      { ts: '2026-12-07T03:50:21.746264Z', event_type: 'apply' },
      { ts: '09:15:00', event_type: 'probe' },
      { event_type: 'no-ts' },
    ],
  };
}

describe('WorkbenchEngine Deep Module Contract & Invariants', () => {
  test('normalizeLiveWorkbench locks sets fallback, ts slicing, weight tier, and immutability', () => {
    const raw = buildGoldenFixtures();
    raw.weight.used_tokens = 750;
    raw.weight.max_tokens = 1000;
    const beforeSnapshot = JSON.stringify(raw);

    const out = engine.normalizeLiveWorkbench(raw);

    expect(JSON.stringify(raw)).toBe(beforeSnapshot);
    expect(out.sets[0]?.label).toBe('Lean Daily');
    expect(out.sets[0]?.desc).toBe('Minimal daily profile');
    expect(out.sets[1]?.label).toBe('Full Stack');
    expect(out.sets[1]?.desc).toBe('Heavy profile');
    expect(out.recent_events?.map(e => e.ts)).toEqual(['03:50:21.746', '09:15:00', '']);
    expect(out.weight.pct).toBe(75);
    expect(out.weight.tier).toBe('medium');

    const zeroMax = structuredClone(raw);
    zeroMax.weight.max_tokens = 0;
    zeroMax.weight.used_tokens = 500;
    const zeroOut = engine.normalizeLiveWorkbench(zeroMax);
    expect(zeroOut.weight.pct).toBe(0);
    expect(zeroOut.weight.tier).toBe('light');

    const minimal = {
      revision: 'r0',
      active_set_id: 'default',
      equipment: [],
      gateway: { enabled: false, default_lease_ttl_secs: 60, hotbar: [] },
      agent_api: { mode: 'propose_only', protected_mcps: [] },
    } as unknown as WorkbenchPayload;
    const minOut = engine.normalizeLiveWorkbench(minimal);
    expect(minOut.sets).toEqual([]);
    expect(minOut.recent_events).toEqual([]);
  });

  test('recomputeWorkbenchDerived locks gateway 15% discount, full-charge rules, tiers, hotbar & set deltas', () => {
    const wb = buildGoldenFixtures();
    engine.recomputeWorkbenchDerived(wb);

    expect(wb.weight).toEqual({
      used_tokens: 805,
      max_tokens: 1000,
      pct: 81,
      tier: 'medium',
      equipped_mcps: 3,
      stashed_mcps: 1,
      equipped_skills: 1,
      stashed_skills: 1,
      estimated_tools: 25,
      max_tools_warn: 100,
    });
    expect(wb.gateway.hotbar).toEqual(['plinth']);
    expect(wb.sets[0]?.active).toBe(true);
    expect(wb.sets[0]?.delta_tokens).toBe(1200 - 805);
    expect(wb.sets[1]?.active).toBe(false);
    expect(wb.sets[1]?.delta_tokens).toBe(3500 - 805);

    wb.gateway.enabled = false;
    engine.recomputeWorkbenchDerived(wb);
    expect(wb.weight.used_tokens).toBe(1187);
    expect(wb.weight.pct).toBe(119);
    expect(wb.weight.tier).toBe('overloaded');

    wb.weight.max_tokens = 0;
    engine.recomputeWorkbenchDerived(wb);
    expect(wb.weight.max_tokens).toBe(12000);
    expect(wb.weight.pct).toBe(10);
    expect(wb.weight.tier).toBe('light');
  });

  test('generateManifestToml locks exact format and 8-MCP cap', () => {
    const wb = buildGoldenFixtures();
    engine.recomputeWorkbenchDerived(wb);
    const toml = engine.generateManifestToml(wb);
    expect(toml).toBe(
      [
        '# ~/.plinth/env.toml — 声明式单一真源 (rev-golden01)',
        'active_profile = "lean-daily"',
        '',
        '[budget]',
        'max_tokens = 1000',
        '[gateway]',
        'enabled = true',
        'default_lease_ttl_secs = 1800',
        'hotbar = ["plinth"]',
        '[agent_api]',
        'mode = "direct_apply"',
        'protected_mcps = ["plinth"]',
        '',
        '[mcp.plinth]',
        'harnesses = ["claude", "codex", "omp"]',
        '[mcp.codegraph]',
        'harnesses = ["claude", "codex"]',
      ].join('\n')
    );

    const many = buildGoldenFixtures();
    many.equipment = Array.from({ length: 12 }, (_, i) => ({
      id: `m${i}`,
      name: `M${i}`,
      kind: 'mcp',
      summary: '',
      ownership: 'equipped',
      hotbar: false,
      harnesses: ['claude'],
      effects: [],
      weight: { tokens: 100, tools: 1 },
    }));
    const manyToml = engine.generateManifestToml(many);
    expect(manyToml).toContain('[mcp.m7]');
    expect(manyToml).not.toContain('[mcp.m8]');
  });

  test('filterEquipment locks harness, domain, quickFilter, issues exclusion & search semantics', () => {
    const eq = buildGoldenFixtures().equipment;
    expect(
      engine
        .filterEquipment(eq, {
          selectedHarness: 'codex',
          selectedDomain: 'all',
          quickFilter: 'all',
          searchQuery: '',
        })
        .map(e => e.id)
    ).toEqual(['plinth', 'codegraph', 'brainstorming']);

    expect(
      engine
        .filterEquipment(eq, {
          selectedHarness: 'ALL',
          selectedDomain: 'warehouse',
          quickFilter: 'all',
          searchQuery: '',
        })
        .map(e => e.id)
    ).toEqual(['playwright', 'archived_skill']);

    expect(
      engine
        .filterEquipment(eq, {
          selectedHarness: 'ALL',
          selectedDomain: 'all',
          quickFilter: 'issues',
          searchQuery: '',
        })
        .map(e => e.id)
    ).toEqual(['codegraph', 'archived_skill']);

    expect(
      engine
        .filterEquipment(eq, {
          selectedHarness: 'ALL',
          selectedDomain: 'skill',
          quickFilter: 'active',
          searchQuery: '渐进式',
        })
        .map(e => e.id)
    ).toEqual(['brainstorming']);
  });

  test('Deterministic property stability across 400 seeded inputs & boundary thresholds', () => {
    const runPass = () => {
      const rng = createRng(0x50b57a7e);
      const outputs: string[] = [];
      for (let i = 0; i < 400; i++) {
        const wb = randomWorkbench(rng, i);
        const before = JSON.stringify(wb);
        const norm = engine.normalizeLiveWorkbench(wb);
        expect(JSON.stringify(wb)).toBe(before);
        engine.recomputeWorkbenchDerived(norm);
        const toml = engine.generateManifestToml(norm);
        const filtered = engine.filterEquipment(norm.equipment, randomCriteria(rng));
        outputs.push(JSON.stringify({ norm, toml, filteredIds: filtered.map(e => e.id) }));
      }
      return outputs;
    };
    expect(runPass()).toEqual(runPass());
  });
});
