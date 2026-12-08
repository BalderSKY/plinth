import type {
  DocumentEngine,
  DocumentEquipmentItem,
  ProgressiveDoc,
  ProgressiveDocSection,
} from './documentEngineContract';

interface BlockParseResult {
  html: string;
  nextIndex: number;
}

const GITHUB_URL_PREFIX = /^https?:\/\/(?:www\.)?github\.com\//i;
const GIT_SUFFIX = /\.git$/i;
const EDGE_SLASHES = /^\/+|\/+$/g;

const TABLE_ROW_PATTERN = /^\|.+\|$/;
const TABLE_SEPARATOR_PATTERN = /^\|[\s:|\-]+\|$/;
const BLOCKQUOTE_PATTERN = /^>\s*/;
const UNORDERED_LIST_PATTERN = /^[-*]\s+/;
const ORDERED_LIST_PATTERN = /^\d+\.\s+/;

const HEADING_RULES: ReadonlyArray<{ pattern: RegExp; tag: 'h3' | 'h2' | 'h1' }> = [
  { pattern: /^###\s+/, tag: 'h3' },
  { pattern: /^##\s+/, tag: 'h2' },
  { pattern: /^#\s+/, tag: 'h1' },
];

function escapeHtml(input: unknown): string {
  return String(input)
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;');
}

function escapeAttr(input: unknown): string {
  return escapeHtml(input).replace(/"/g, '&quot;');
}

function normalizeGithubRepo(raw: unknown): string {
  const cleaned = String(raw || '')
    .trim()
    .replace(GITHUB_URL_PREFIX, '')
    .replace(GIT_SUFFIX, '')
    .replace(EDGE_SLASHES, '');
  const parts = cleaned.split('/').filter(Boolean);
  if (parts.length < 2) {
    return '';
  }
  return `${parts[0]}/${parts[1]}`;
}

function decodeBase64Utf8(b64: unknown): string {
  const binary = atob(String(b64 || '').replace(/\s+/g, ''));
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) {
    bytes[i] = binary.charCodeAt(i);
  }
  return new TextDecoder('utf-8').decode(bytes);
}

function renderInlineMarkdown(source: string): string {
  return escapeHtml(source)
    .replace(/`([^`]+)`/g, '<code>$1</code>')
    .replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>')
    .replace(/\[([^\]]+)\]\((https?:\/\/[^)]+)\)/g, '<a href="$2" target="_blank" rel="noopener">$1</a>');
}

function splitTableRow(line: string): string[] {
  return line
    .trim()
    .slice(1, -1)
    .split('|')
    .map((cell) => cell.trim());
}

function parseFencedCodeBlock(lines: readonly string[], startIndex: number): BlockParseResult {
  const lang = lines[startIndex].trim().slice(3).trim() || 'text';
  const codeLines: string[] = [];
  let index = startIndex + 1;

  while (index < lines.length && !lines[index].trim().startsWith('```')) {
    codeLines.push(lines[index]);
    index += 1;
  }
  if (index < lines.length) {
    index += 1;
  }

  const html =
    `<div class="md-code-wrap"><div class="md-code-lang">${escapeHtml(lang)}</div>` +
    `<pre>${escapeHtml(codeLines.join('\n'))}</pre></div>`;
  return { html, nextIndex: index };
}

function parsePipeTable(lines: readonly string[], startIndex: number): BlockParseResult {
  const headers = splitTableRow(lines[startIndex]);
  const rows: string[][] = [];
  let index = startIndex + 2;

  while (index < lines.length && TABLE_ROW_PATTERN.test(lines[index].trim())) {
    rows.push(splitTableRow(lines[index]));
    index += 1;
  }

  const headerHtml = headers.map((header) => `<th>${renderInlineMarkdown(header)}</th>`).join('');
  const bodyHtml = rows
    .map((row) => `<tr>${row.map((cell) => `<td>${renderInlineMarkdown(cell)}</td>`).join('')}</tr>`)
    .join('');

  return {
    html: `<table class="md-table"><thead><tr>${headerHtml}</tr></thead><tbody>${bodyHtml}</tbody></table>`,
    nextIndex: index,
  };
}

function tryParseHeading(line: string): string | null {
  for (const rule of HEADING_RULES) {
    if (rule.pattern.test(line)) {
      return `<${rule.tag}>${renderInlineMarkdown(line.replace(rule.pattern, ''))}</${rule.tag}>`;
    }
  }
  return null;
}

function parseBlockquote(lines: readonly string[], startIndex: number): BlockParseResult {
  const quotedLines: string[] = [];
  let index = startIndex;

  while (index < lines.length && BLOCKQUOTE_PATTERN.test(lines[index])) {
    quotedLines.push(lines[index].replace(BLOCKQUOTE_PATTERN, ''));
    index += 1;
  }

  return {
    html: `<blockquote>${quotedLines.map(renderInlineMarkdown).join('<br>')}</blockquote>`,
    nextIndex: index,
  };
}

function parseListBlock(
  lines: readonly string[],
  startIndex: number,
  markerPattern: RegExp,
  tag: 'ul' | 'ol',
): BlockParseResult {
  const items: string[] = [];
  let index = startIndex;

  while (index < lines.length && markerPattern.test(lines[index].trim())) {
    items.push(lines[index].trim().replace(markerPattern, ''));
    index += 1;
  }

  const itemsHtml = items.map((item) => `<li>${renderInlineMarkdown(item)}</li>`).join('');
  return { html: `<${tag}>${itemsHtml}</${tag}>`, nextIndex: index };
}

function parseNextBlock(lines: readonly string[], index: number): BlockParseResult | null {
  const line = lines[index];
  const trimmed = line.trim();

  if (trimmed.startsWith('```')) {
    return parseFencedCodeBlock(lines, index);
  }
  if (
    TABLE_ROW_PATTERN.test(trimmed) &&
    index + 1 < lines.length &&
    TABLE_SEPARATOR_PATTERN.test(lines[index + 1].trim())
  ) {
    return parsePipeTable(lines, index);
  }

  const heading = tryParseHeading(line);
  if (heading !== null) {
    return { html: heading, nextIndex: index + 1 };
  }
  if (BLOCKQUOTE_PATTERN.test(line)) {
    return parseBlockquote(lines, index);
  }
  if (UNORDERED_LIST_PATTERN.test(trimmed)) {
    return parseListBlock(lines, index, UNORDERED_LIST_PATTERN, 'ul');
  }
  if (ORDERED_LIST_PATTERN.test(trimmed)) {
    return parseListBlock(lines, index, ORDERED_LIST_PATTERN, 'ol');
  }
  if (trimmed === '') {
    return null;
  }

  return { html: `<p>${renderInlineMarkdown(line)}</p>`, nextIndex: index + 1 };
}

function renderMarkdownToHtml(md: unknown): string {
  const lines = String(md || '').replace(/\r\n/g, '\n').split('\n');
  const htmlOut: string[] = [];
  let index = 0;

  while (index < lines.length) {
    const block = parseNextBlock(lines, index);
    if (block === null) {
      index += 1;
      continue;
    }
    htmlOut.push(block.html);
    index = block.nextIndex;
  }

  return `<div class="md-doc">${htmlOut.join('')}</div>`;
}

function formatTomlStringList(values: readonly string[]): string {
  return values.map((value) => `"${value}"`).join(', ');
}

function renderEquipmentReadme(item: DocumentEquipmentItem): string {
  const kindLabel = item.kind === 'mcp' ? 'MCP 服务' : 'Skill 工作流';
  const hotbarNote = item.hotbar ? '（已钉入常驻槽）' : '';
  const harnessesDisplay = item.harnesses.length
    ? item.harnesses.map((harness) => `\`${harness}\``).join(', ')
    : '暂未投射';

  return `# ${item.name} (${kindLabel})

> ${item.summary}

## 能力规格总览

| 属性 | 当前值 |
| :--- | :--- |
| 模块标识 | \`${item.id}\` |
| 能力类型 | \`${item.kind.toUpperCase()}\` |
| 来源仓库 | \`${item.source_name}\` |
| 启动上下文开销 | **${item.weight.tokens} tokens** · ${item.weight.tools} 个工具 |
| 当前状态 | \`${item.ownership}\` ${hotbarNote} |
| 已投射宿主 | ${harnessesDisplay} |

## 启动与通信配置

\`\`\`toml
[equipment.${item.id}]
kind = "${item.kind}"
ownership = "${item.ownership}"
transport = "${item.transport || 'skill_md'}"
endpoint = "${item.endpoint || item.path || 'builtin'}"
args = [${formatTomlStringList(item.args || [])}]
harnesses = [${formatTomlStringList(item.harnesses)}]
\`\`\`

## 使用与运维说明

1. **直接操纵**：可在 Plinth 主矩阵中点击对应宿主的八角光学插槽，单独开启或取消该能力在特定宿主中的投影。
2. **安全回档**：所有变更在写入本机宿主文件前均会创建不可变快照，随时可 1 秒无损恢复。
3. **网关懒加载**：若该能力非高频必用，可移出常驻槽并开启 Gateway 模式以零成本按需路由。`;
}

function renderRepositoryReadme(repo: string): string {
  return `# ${repo}

> 通过 Plinth GitHub Dry-Run 模块接入的远端能力仓库。

## 仓库接入说明

- **仓库标识**：\`${repo}\`
- **拉取模式**：只读 Dry-Run 预检（不修改本地磁盘配置）
- **安全机制**：接入前自动校验版本锁定状态与潜在明文密钥泄漏风险

## 在 Plinth 中注册此仓库源

\`\`\`toml
[[sources]]
provider = "github"
repo = "${repo}"
ref = "main"
auto_snapshot = true
\`\`\`

## 下一步操作

1. 点击「Dry 读取仓库信息」检查最新 Release 与 Token 预算影响。
2. 点击「仅添加到源清单」或「确认更新并自动备份快照」完成安全接入。`;
}

function generateFallbackReadme(repo: string, item?: DocumentEquipmentItem | null): string {
  if (item) {
    return renderEquipmentReadme(item);
  }
  return renderRepositoryReadme(repo);
}

function estimateTokens(charCount: number): number {
  return Math.ceil(charCount / 4);
}

function buildFallbackProgressiveDoc(item: DocumentEquipmentItem): ProgressiveDoc {
  const isSkill = item.kind === 'skill';
  const docType: ProgressiveDoc['doc_type'] = isSkill ? 'SKILL.md' : 'README.md';
  const fmRaw = isSkill ? `name: ${item.id}\ndescription: ${item.summary}` : null;

  const rawMd = isSkill
    ? `---\n${fmRaw}\n---\n\n# ${item.name}\n\n## 触发时机与职责\n\n${item.summary}\n\n## 执行原则\n\n- 归属域：\`${item.domain}\`\n- 来源：\`${item.source_name}\`\n- 投影宿主：\`${item.harnesses.join(', ') || '无'}\`\n`
    : `# ${item.name}\n\n## 能力概览\n\n${item.summary}\n\n## 通信与参数\n\n- 传输协议：\`${item.transport || 'stdio'}\`\n- 端点：\`${item.endpoint || 'builtin'}\`\n- 预算占用：\`${item.weight.tokens}t / ${item.weight.tools} tools\`\n`;

  const body = isSkill ? rawMd.split('---\n\n').slice(1).join('---\n\n') : rawMd;

  const sections: ProgressiveDocSection[] = [
    {
      level: 2,
      title: isSkill ? '触发时机与职责' : '能力概览',
      bytes: item.summary.length,
      est_tokens: estimateTokens(item.summary.length),
      body: item.summary,
    },
    {
      level: 2,
      title: isSkill ? '执行原则' : '通信与参数',
      bytes: 120,
      est_tokens: 30,
      body: `- 传输/类型：\`${item.transport || 'SKILL.md'}\`\n- 端点/路径：\`${item.endpoint || item.path || 'builtin'}\`\n- 宿主：\`${item.harnesses.join(', ') || '未投影'}\``,
    },
  ];

  return {
    id: item.id,
    kind: item.kind,
    doc_type: docType,
    source_path: item.path || null,
    frontmatter_raw: fmRaw,
    frontmatter_bytes: fmRaw ? fmRaw.length : 0,
    frontmatter_tokens: fmRaw ? estimateTokens(fmRaw.length) : 0,
    body_bytes: body.length,
    body_tokens: estimateTokens(body.length),
    raw_markdown: rawMd,
    sections,
    companion_files: [],
    active_file: docType,
  };
}

export function createCandidateDocumentEngine(): DocumentEngine {
  return {
    escapeHtml,
    escapeAttr,
    normalizeGithubRepo,
    decodeBase64Utf8,
    renderMarkdownToHtml,
    generateFallbackReadme,
    buildFallbackProgressiveDoc,
  };
}

export const candidateDocumentEngine: DocumentEngine = createCandidateDocumentEngine();
