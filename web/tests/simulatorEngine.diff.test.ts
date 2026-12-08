import { describe, expect, test } from 'bun:test';
import type {
  SimulatorClock,
  SimulatorState,
} from '../src/console/strangler/simulatorEngineContract';
import { simulatorEngineFacade as sim } from '../src/console/strangler/simulatorEngineFacade';

function createDeterministicClock(seed = 1): SimulatorClock {
  let n = seed;
  return {
    nextRevision: () => `rev-det${String(n++).padStart(6, '0')}e9`,
    nextManifestHash: () => `sha256:det${String(n++).padStart(6, '0')}`,
    formatTimeHHMMSS: () => `12:00:${String(n++ % 60).padStart(2, '0')}`,
    formatEventTs: () =>
      `12:00:${String(n % 60).padStart(2, '0')}.${String((n++ * 17) % 1000).padStart(3, '0')}`,
  };
}

function makeStateFromScenario(scenario: string): SimulatorState {
  const built = sim.buildScenarioState(scenario);
  return {
    workbench: built.workbench,
    diagnostics: built.diagnostics,
    outOfSyncPaths: new Set(built.outOfSyncPaths),
    conflictError: null,
    wireStats: { calls: 1, revChecked: 1, lastRoute: 'GET /api/v1/workbench' },
    eventSeq: 600,
  };
}

describe('SimulatorEngine Deep Module Contract & Invariants', () => {
  test('All 5 stress scenarios build deterministically with expected invariants', () => {
    expect(sim.buildScenarioState('empty_bare').workbench.equipment.length).toBe(0);
    expect(sim.buildScenarioState('healthy_daily').workbench.weight.tier).toBe('light');
    expect(sim.buildScenarioState('bloat_40x80').workbench.weight.tier).toBe('overloaded');
    const crisis = sim.buildScenarioState('drift_breaker_crisis');
    expect(crisis.workbench.guard.open_breakers).toEqual(['~/.codex/config.toml']);
    expect(crisis.drawerOpen).toBe(true);
    const coop = sim.buildScenarioState('agent_coop_leases');
    expect(coop.workbench.leases.length).toBe(1);
    expect(coop.workbench.proposals.length).toBe(1);
  });

  test('dispatchApiV1 enforces 409 conflict, 403 locked, 400 unpinned, secret redaction & full route matrix', () => {
    const st = makeStateFromScenario('healthy_daily');
    const clk = createDeterministicClock(10);

    const r409 = sim.dispatchApiV1(
      st,
      'POST',
      '/api/v1/gateway',
      { enabled: true, expected_revision: 'rev-stale' },
      clk
    );
    expect(r409.response.code).toBe('REVISION_CONFLICT');
    expect(st.conflictError?.code).toBe('REVISION_CONFLICT');

    const r403 = sim.dispatchApiV1(st, 'POST', '/api/v1/equipment/plinth', { action: 'stash' }, clk);
    expect(r403.response.code).toBe('LOCKED_EQUIPMENT');

    const r400 = sim.dispatchApiV1(st, 'POST', '/api/v1/equipment/playwright', { action: 'equip' }, clk);
    expect(r400.response.code).toBe('UNPINNED_CONFIRM_REQUIRED');
    expect(r400.effects.some(e => e.type === 'open_unpinned_modal')).toBe(true);

    const rEquip = sim.dispatchApiV1(
      st,
      'POST',
      '/api/v1/equipment/playwright',
      { action: 'equip', allow_unpinned: true },
      clk
    );
    expect(rEquip.response.ok).toBe(true);

    const rSecret = sim.dispatchApiV1(
      st,
      'PUT',
      '/api/v1/manifest/toml',
      { toml: 'active_profile = "default"\napi_key = "sk-proj1234567890"' },
      clk
    );
    expect(rSecret.response.code).toBe('VALIDATION_FAILED');

    const rToml = sim.dispatchApiV1(
      st,
      'PUT',
      '/api/v1/manifest/toml',
      { toml: 'active_profile = "default"\n' },
      clk
    );
    expect(rToml.response.ok).toBe(true);
    expect(rToml.response.snapshot_id).toBe('gen-043');
  });

  test('Full scenario route matrix & 40-event audit ring cap remain deterministic', () => {
    const crisis = makeStateFromScenario('drift_breaker_crisis');
    const clk = createDeterministicClock(100);
    expect(sim.dispatchApiV1(crisis, 'POST', '/api/v1/equipment/docker_root', { action: 'unseal' }, clk).response.ok).toBe(true);
    expect(sim.dispatchApiV1(crisis, 'POST', '/api/v1/guard/reset_breakers', {}, clk).response.ok).toBe(true);
    expect(crisis.workbench.guard.open_breakers).toEqual([]);

    const coop = makeStateFromScenario('agent_coop_leases');
    expect(sim.dispatchApiV1(coop, 'POST', '/api/v1/proposals/prop-pw-42/approve', {}, clk).response.ok).toBe(true);
    expect(sim.dispatchApiV1(coop, 'POST', '/api/v1/leases/lease-pg-01/promote', {}, clk).response.ok).toBe(true);

    const bare = makeStateFromScenario('empty_bare');
    for (let i = 0; i < 45; i++) {
      sim.logAuditEvent(bare, 'ev', 'claude', `/p/${i}`, `d-${i}`, i, i % 2 === 0, clk);
    }
    expect(bare.workbench.recent_events?.length).toBeLessThanOrEqual(40);
    expect(sim.pushGeneration(bare, 'first', clk)).toBe('gen-001');
  });
});
