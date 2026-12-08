import { describe, expect, test } from 'bun:test';
import type { DocumentEquipmentItem } from '../src/console/strangler/documentEngineContract';
import { documentEngineFacade as engine } from '../src/console/strangler/documentEngineFacade';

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

function encodeUtf8Base64(text: string): string {
  const bytes = new TextEncoder().encode(text);
  let bin = '';
  for (const b of bytes) bin += String.fromCharCode(b);
  return btoa(bin);
}

const MD_BLOCKS = [
  '# Top Heading with **bold** and `code`',
  '## Second Level [Link](https://example.com/a?x=1&y=2)',
  '### Third Level <script>alert(1)</script>',
  '#### Fourth Level falls through to paragraph',
  '> Quote line 1 with `inline`\n> Quote line 2 with **strong**',
  '- bullet one\n* bullet two\n  - indented bullet with [unsafe](javascript:alert(1))',
  '1. first ordered\n2. second ordered\n10. tenth ordered',
  '```toml\nname = "plinth"\nargs = ["<tag>", "&"]\n```',
  '```\nplain code block\n```',
  '| Col A | Col B |\n| :--- | ---: |\n| `val1` | **val2** |\n| <x> | [doc](http://localhost:4242) |',
  '| not a table |\nplain line after pipe',
  '',
  'Plain paragraph with 中文、符号 & <tags> and **multiple** `tokens`.',
] as const;

const RAW_REPOS = [
  'upstash/context7',
  'https://github.com/upstash/context7.git',
  'http://www.github.com/BalderSKY/plinth/tree/main',
  '  /microsoft/playwright-mcp/  ',
  'GITHUB.COM/invalid',
  'only-one-segment',
  '',
  null,
  undefined,
  'https://GITHUB.COM/owner/repo.GIT',
] as const;

function randomItem(rng: () => number, idx: number): DocumentEquipmentItem {
  const isSkill = rng() > 0.5;
  const harnesses = ['claude', 'codex', 'antigravity', 'omp', 'pi'].filter(() => rng() > 0.5);
  return {
    id: `item_${idx}`,
    name: isSkill ? `Skill ${idx}` : `MCP-${idx}`,
    kind: isSkill ? 'skill' : 'mcp',
    domain: isSkill ? 'workflow' : 'engineering',
    summary: pick(rng, [
      'Explore product requirements & architecture',
      '中文渐进式披露摘要 <test>',
      'Simple summary',
      '',
    ]),
    ownership: pick(rng, ['equipped', 'leased', 'stashed']),
    source_name: pick(rng, ['Builtin Armory', 'GitHub · upstash/context7', 'Local Vault']),
    hotbar: rng() > 0.6,
    harnesses,
    weight: {
      tokens: pick(rng, [0, 36, 180, 350, 850]),
      tools: pick(rng, [0, 1, 6, 14]),
    },
    transport: rng() > 0.4 ? 'stdio' : null,
    endpoint: rng() > 0.4 ? 'npx' : null,
    path: rng() > 0.5 ? `/home/alice/.agents/skills/item_${idx}/SKILL.md` : null,
    args: rng() > 0.4 ? ['-y', `pkg@${idx}`] : undefined,
  };
}

function randomMarkdown(rng: () => number): string {
  const blockCount = 1 + Math.floor(rng() * 6);
  const sep = rng() > 0.5 ? '\r\n\r\n' : '\n\n';
  const chosen: string[] = [];
  for (let i = 0; i < blockCount; i++) {
    chosen.push(pick(rng, MD_BLOCKS));
  }
  if (rng() > 0.85) {
    chosen.push('```rust\nfn unclosed() {}');
  }
  return chosen.join(sep);
}

describe('DocumentEngine Deep Module Contract & Invariants', () => {
  test('escapeHtml & escapeAttr handle special chars and non-string primitives', () => {
    expect(engine.escapeHtml('<script>&"test"</script>')).toBe(
      '&lt;script&gt;&amp;"test"&lt;/script&gt;'
    );
    expect(engine.escapeAttr('<div title="x&y">')).toBe('&lt;div title=&quot;x&amp;y&quot;&gt;');
    expect(engine.escapeHtml(123)).toBe('123');
    expect(engine.escapeAttr(null)).toBe('null');
  });

  test('normalizeGithubRepo normalizes URLs, .git suffix, slashes, and invalid inputs', () => {
    expect(engine.normalizeGithubRepo('https://github.com/upstash/context7.git')).toBe(
      'upstash/context7'
    );
    expect(engine.normalizeGithubRepo('http://www.github.com/BalderSKY/plinth/issues/1')).toBe(
      'BalderSKY/plinth'
    );
    expect(engine.normalizeGithubRepo('  /owner/repo/  ')).toBe('owner/repo');
    expect(engine.normalizeGithubRepo('single')).toBe('');
    expect(engine.normalizeGithubRepo('')).toBe('');
    expect(engine.normalizeGithubRepo(null)).toBe('');
  });

  test('decodeBase64Utf8 decodes multiline UTF-8 & CJK base64 strings', () => {
    const sample = '# Plinth 控制台\n> 多宿主配置中心 🚀';
    const b64 = encodeUtf8Base64(sample);
    const wrapped = `${b64.slice(0, 8)}\n  ${b64.slice(8, 20)}\r\n${b64.slice(20)}`;
    expect(engine.decodeBase64Utf8(wrapped)).toBe(sample);
    expect(engine.decodeBase64Utf8('')).toBe('');
  });

  test('renderMarkdownToHtml locks headings, code blocks, tables, lists, quotes, XSS & link safety', () => {
    const md = [
      '# Title `x`',
      '## Sub **bold**',
      '### H3 [ok](https://example.com) [bad](javascript:alert(1))',
      '',
      '> q1',
      '> q2 <img onerror=1>',
      '',
      '- u1',
      '* u2',
      '',
      '1. o1',
      '2. o2',
      '',
      '| H1 | H2 |',
      '| :--- | ---: |',
      '| `a` | **b** |',
      '',
      '```ts',
      'const x = a < b && c > d;',
      '```',
    ].join('\r\n');

    const html = engine.renderMarkdownToHtml(md);
    expect(html).toContain('<h1>Title <code>x</code></h1>');
    expect(html).toContain('<h2>Sub <strong>bold</strong></h2>');
    expect(html).toContain(
      '<h3>H3 <a href="https://example.com" target="_blank" rel="noopener">ok</a> [bad](javascript:alert(1))</h3>'
    );
    expect(html).toContain('<blockquote>q1<br>q2 &lt;img onerror=1&gt;</blockquote>');
    expect(html).toContain('<ul><li>u1</li><li>u2</li></ul>');
    expect(html).toContain('<ol><li>o1</li><li>o2</li></ol>');
    expect(html).toContain(
      '<table class="md-table"><thead><tr><th>H1</th><th>H2</th></tr></thead><tbody><tr><td><code>a</code></td><td><strong>b</strong></td></tr></tbody></table>'
    );
    expect(html).toContain(
      '<div class="md-code-wrap"><div class="md-code-lang">ts</div><pre>const x = a &lt; b &amp;&amp; c &gt; d;</pre></div>'
    );
    expect(engine.renderMarkdownToHtml(null)).toBe('<div class="md-doc"></div>');
  });

  test('generateFallbackReadme & buildFallbackProgressiveDoc lock skill vs mcp output', () => {
    const skillItem: DocumentEquipmentItem = {
      id: 'brainstorming',
      name: 'brainstorming',
      kind: 'skill',
      domain: 'workflow',
      summary: 'Design before coding',
      ownership: 'equipped',
      source_name: 'Builtin Armory',
      hotbar: false,
      harnesses: ['claude', 'codex'],
      weight: { tokens: 36, tools: 0 },
      path: '/home/alice/.agents/skills/brainstorming/SKILL.md',
    };

    const doc = engine.buildFallbackProgressiveDoc(skillItem);
    expect(doc.doc_type).toBe('SKILL.md');
    expect(doc.frontmatter_raw).toBe('name: brainstorming\ndescription: Design before coding');
    expect(doc.frontmatter_bytes).toBe(doc.frontmatter_raw!.length);
    expect(doc.sections.length).toBe(2);
    expect(doc.active_file).toBe('SKILL.md');

    const readmeWithItem = engine.generateFallbackReadme('owner/repo', skillItem);
    expect(readmeWithItem).toContain('# brainstorming (Skill 工作流)');
    expect(readmeWithItem).toContain('| 能力类型 | `SKILL` |');

    const readmeRepoOnly = engine.generateFallbackReadme('upstash/context7');
    expect(readmeRepoOnly).toContain('# upstash/context7');
    expect(readmeRepoOnly).toContain('repo = "upstash/context7"');
  });

  test('Deterministic stability across 200 seeded inputs & XSS safety invariants', () => {
    const runPass = () => {
      const rng = createRng(0xd0c0cafe);
      const snaps: string[] = [];
      for (let i = 0; i < 200; i++) {
        const item = randomItem(rng, i);
        const md = randomMarkdown(rng);
        const repo = pick(rng, RAW_REPOS);
        const html = engine.renderMarkdownToHtml(md);
        expect(html).not.toContain('<script>');
        expect(html).not.toContain('href="javascript:');
        snaps.push(
          JSON.stringify({
            normRepo: engine.normalizeGithubRepo(repo),
            html,
            readmeItem: engine.generateFallbackReadme('upstash/context7', item),
            doc: engine.buildFallbackProgressiveDoc(item),
          })
        );
      }
      return snaps;
    };
    expect(runPass()).toEqual(runPass());
  });
});
