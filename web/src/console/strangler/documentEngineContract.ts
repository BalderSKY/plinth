/**
 * Strangler Fig Contract Boundary (Cut #2): Console Document & Markdown Pipeline
 *
 * Defines the minimal external contract extracted from web/src/console/runtime.js
 * for HTML escaping, Markdown-to-HTML rendering, GitHub repo normalization,
 * Base64 UTF-8 decoding, and fallback README / progressive doc synthesis.
 */

export interface DocumentEquipmentWeight {
  tokens: number;
  tools: number;
}

export interface DocumentEquipmentItem {
  id: string;
  name: string;
  kind: string;
  domain?: string;
  summary: string;
  ownership: string;
  source_name: string;
  hotbar: boolean;
  harnesses: string[];
  weight: DocumentEquipmentWeight;
  transport?: string | null;
  endpoint?: string | null;
  path?: string | null;
  args?: string[] | null;
  [key: string]: unknown;
}

export interface ProgressiveDocSection {
  level: number;
  title: string;
  bytes: number;
  est_tokens: number;
  body: string;
}

export interface ProgressiveDoc {
  id: string;
  kind: string;
  doc_type: 'SKILL.md' | 'README.md';
  source_path: string | null;
  frontmatter_raw: string | null;
  frontmatter_bytes: number;
  frontmatter_tokens: number;
  body_bytes: number;
  body_tokens: number;
  raw_markdown: string;
  sections: ProgressiveDocSection[];
  companion_files: unknown[];
  active_file: 'SKILL.md' | 'README.md';
}

export interface DocumentEngine {
  escapeHtml(input: unknown): string;
  escapeAttr(input: unknown): string;
  normalizeGithubRepo(raw: unknown): string;
  decodeBase64Utf8(b64: unknown): string;
  renderMarkdownToHtml(md: unknown): string;
  generateFallbackReadme(repo: string, item?: DocumentEquipmentItem | null): string;
  buildFallbackProgressiveDoc(item: DocumentEquipmentItem): ProgressiveDoc;
}
