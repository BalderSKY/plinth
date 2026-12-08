import type {
  BudgetTier,
  EquipmentFilterCriteria,
  EquipmentRecord,
  WorkbenchEngine,
  WorkbenchPayload,
} from './workbenchEngineContract';

const DEFAULT_MAX_TOKENS = 12000;
const GATEWAY_PROXY_TOKEN_RATIO = 0.15;
const MAX_TOOLS_WARN = 100;
const MANIFEST_MCP_LIMIT = 8;

function classifyBudgetTier(pct: number): BudgetTier {
  if (pct > 100) return 'overloaded';
  if (pct >= 75) return 'medium';
  return 'light';
}

function isActiveEquipment(item: EquipmentRecord): boolean {
  return item.ownership === 'equipped' || item.ownership === 'leased';
}

function formatTomlStringArray(values: readonly string[]): string {
  return `[${values.map((value) => `"${value}"`).join(', ')}]`;
}

function matchesDomain(item: EquipmentRecord, domain: string): boolean {
  if (domain === 'mcp') return item.kind === 'mcp';
  if (domain === 'skill') return item.kind === 'skill';
  if (domain === 'warehouse') return item.ownership === 'stashed';
  return true;
}

function matchesQuickFilter(item: EquipmentRecord, quickFilter: string): boolean {
  if (quickFilter === 'active') return isActiveEquipment(item);
  if (quickFilter === 'hotbar') return Boolean(item.hotbar);
  if (quickFilter === 'issues') {
    return item.effects.some((effect) => effect !== 'locked' && effect !== 'unpinned');
  }
  return true;
}

function matchesSearch(item: EquipmentRecord, normalizedQuery: string): boolean {
  if (!normalizedQuery) return true;
  const haystack = `${item.name} ${item.kind} ${item.summary} ${item.effects.join(' ')}`.toLowerCase();
  return haystack.includes(normalizedQuery);
}

function normalizeLiveWorkbench(raw: WorkbenchPayload): WorkbenchPayload {
  const wb = structuredClone(raw);

  wb.sets = (wb.sets || []).map((set) => ({
    ...set,
    label: set.label || set.name || set.id,
    desc: set.desc || set.summary || '',
  }));

  wb.recent_events = (wb.recent_events || []).map((event) => ({
    ...event,
    ts: event.ts && event.ts.length > 12 ? event.ts.slice(11, 23) : event.ts || '',
  }));

  if (wb.weight) {
    const pct =
      wb.weight.max_tokens > 0
        ? Math.round((wb.weight.used_tokens / wb.weight.max_tokens) * 100)
        : 0;
    wb.weight.pct = pct;
    wb.weight.tier = classifyBudgetTier(pct);
  }

  return wb;
}

function recomputeWorkbenchDerived(wb: WorkbenchPayload): void {
  let usedTokens = 0;
  let estimatedTools = 0;
  let equippedMcps = 0;
  let stashedMcps = 0;
  let equippedSkills = 0;
  let stashedSkills = 0;

  for (const item of wb.equipment) {
    const active = isActiveEquipment(item);

    if (item.kind === 'mcp') {
      if (active) equippedMcps += 1;
      else stashedMcps += 1;
    } else {
      if (active) equippedSkills += 1;
      else stashedSkills += 1;
    }

    if (!active) continue;

    const fullCharge =
      !wb.gateway.enabled ||
      item.hotbar ||
      item.ownership === 'leased' ||
      item.kind === 'skill';
    usedTokens += fullCharge
      ? item.weight.tokens
      : Math.round(item.weight.tokens * GATEWAY_PROXY_TOKEN_RATIO);
    estimatedTools += item.weight.tools;
  }

  const maxTokens = wb.weight.max_tokens || DEFAULT_MAX_TOKENS;
  const pct = Math.round((usedTokens / maxTokens) * 100);

  wb.weight = {
    used_tokens: usedTokens,
    max_tokens: maxTokens,
    pct,
    tier: classifyBudgetTier(pct),
    equipped_mcps: equippedMcps,
    stashed_mcps: stashedMcps,
    equipped_skills: equippedSkills,
    stashed_skills: stashedSkills,
    estimated_tools: estimatedTools,
    max_tools_warn: MAX_TOOLS_WARN,
  };

  wb.gateway.hotbar = wb.equipment.filter((item) => item.hotbar).map((item) => item.id);

  for (const set of wb.sets) {
    set.active = set.id === wb.active_set_id;
    set.delta_tokens = set.est_tokens - usedTokens;
  }
}

function generateManifestToml(wb: WorkbenchPayload): string {
  const lines: string[] = [
    `# ~/.plinth/env.toml — 声明式单一真源 (${wb.revision})`,
    `active_profile = "${wb.active_set_id}"`,
    '',
    '[budget]',
    `max_tokens = ${wb.weight.max_tokens}`,
    '[gateway]',
    `enabled = ${wb.gateway.enabled}`,
    `default_lease_ttl_secs = ${wb.gateway.default_lease_ttl_secs}`,
    `hotbar = ${formatTomlStringArray(wb.gateway.hotbar)}`,
    '[agent_api]',
    `mode = "${wb.agent_api.mode}"`,
    `protected_mcps = ${formatTomlStringArray(wb.agent_api.protected_mcps)}`,
    '',
  ];

  const equippedMcps = wb.equipment
    .filter((item) => item.kind === 'mcp' && item.ownership === 'equipped')
    .slice(0, MANIFEST_MCP_LIMIT);

  for (const mcp of equippedMcps) {
    lines.push(`[mcp.${mcp.id}]`);
    lines.push(`harnesses = ${formatTomlStringArray(mcp.harnesses)}`);
  }

  return lines.join('\n');
}

function filterEquipment(
  equipment: EquipmentRecord[],
  criteria: EquipmentFilterCriteria
): EquipmentRecord[] {
  const normalizedQuery = criteria.searchQuery ? criteria.searchQuery.toLowerCase() : '';

  return equipment.filter((item) => {
    if (
      criteria.selectedHarness !== 'ALL' &&
      !item.harnesses.includes(criteria.selectedHarness)
    ) {
      return false;
    }
    if (!matchesDomain(item, criteria.selectedDomain)) return false;
    if (!matchesQuickFilter(item, criteria.quickFilter)) return false;
    return matchesSearch(item, normalizedQuery);
  });
}

export function createCandidateWorkbenchEngine(): WorkbenchEngine {
  return {
    normalizeLiveWorkbench,
    recomputeWorkbenchDerived,
    generateManifestToml,
    filterEquipment,
  };
}

export const candidateWorkbenchEngine: WorkbenchEngine = createCandidateWorkbenchEngine();
