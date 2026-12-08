import { describe, expect, test } from 'bun:test';
import { catalogRegistryFacade as catalog } from '../src/console/strangler/catalogRegistryFacade';

describe('CatalogRegistry Deep Module Contract & Invariants', () => {
  test('Catalog counts, default theme, and fixture invariants are locked', () => {
    expect(Object.keys(catalog.getIcons()).length).toBe(9);
    expect(catalog.getScenarioList().length).toBe(6);
    expect(catalog.getHarnessMeta().map(h => h.harness)).toEqual([
      'claude',
      'codex',
      'antigravity',
      'omp',
      'pi',
    ]);
    expect(catalog.getStylePresets().length).toBe(10);
    expect(catalog.createExtensionRegistry().slots.length).toBe(4);
    expect(Object.keys(catalog.getRepoReadmeLibrary()).sort()).toEqual([
      'microsoft/playwright-mcp',
      'modelcontextprotocol/servers',
      'upstash/context7',
    ]);
    const ui = catalog.createDefaultUiState();
    expect(ui.theme).toBe('braun-alabaster');
    expect(ui.multiSelected instanceof Set).toBe(true);
    expect(ui.outOfSyncPaths instanceof Set).toBe(true);
    expect(ui.remoteSync.repos.length).toBe(3);

    const healthy = catalog.createHealthyEquipment();
    expect(healthy.length).toBe(14);
    expect(healthy.some(e => e.id === 'plinth' && e.locked)).toBe(true);

    const bloat = catalog.buildBloat40x80Equipment();
    expect(bloat.length).toBe(120);

    expect(catalog.harnessPathsFromNames(['claude', 'codex', 'unknown-host'])).toEqual([
      '~/.claude.json',
      '~/.codex/config.toml',
      'unknown-host',
    ]);
  });

  test('Factory calls produce isolated fresh instances (no shared mutation leakage)', () => {
    const a = catalog.createHealthyEquipment();
    const b = catalog.createHealthyEquipment();
    a[0]!.ownership = 'stashed';
    expect(b[0]!.ownership).toBe('equipped');

    const uiA = catalog.createDefaultUiState();
    const uiB = catalog.createDefaultUiState();
    uiA.multiSelected.add('codegraph');
    expect(uiB.multiSelected.size).toBe(0);
  });
});
