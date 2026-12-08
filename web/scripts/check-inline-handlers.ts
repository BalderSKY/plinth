/**
 * Deterministic static guardrail: verifies that every top-level identifier
 * referenced inside inline DOM event attributes (`onclick="..."`, `oninput="..."`, etc.)
 * across shell markup, runtime, and view renderers is explicitly exposed on `window`
 * in `web/src/console/runtime.js`.
 */

import fs from 'node:fs';
import path from 'node:path';
import { CONSOLE_SHELL_HTML } from '../src/console/shellMarkup';

const WEB_ROOT = path.resolve(import.meta.dir, '..');
const RUNTIME_PATH = path.join(WEB_ROOT, 'src/console/runtime.js');
const VIEW_RENDERER_PATH = path.join(WEB_ROOT, 'src/console/strangler/candidateViewRenderer.ts');

const BUILTIN_KEYWORDS = new Set([
  'this',
  'event',
  'true',
  'false',
  'null',
  'undefined',
  'if',
  'else',
  'return',
  'new',
  'typeof',
  'void',
  'const',
  'let',
  'var',
  'document',
  'window',
  'console',
  'Math',
  'JSON',
  'Array',
  'Object',
  'String',
  'Number',
  'Boolean',
  'encodeURIComponent',
  'decodeURIComponent',
  'parseInt',
  'parseFloat',
  'alert',
  'confirm',
]);

const runtimeSrc = fs.readFileSync(RUNTIME_PATH, 'utf8');
const exposedOnWindow = new Set<string>();
for (const match of runtimeSrc.matchAll(/window\.([A-Za-z_$][\w$]*)\s*=/g)) {
  exposedOnWindow.add(match[1]!);
}

const sources: Array<{ name: string; content: string }> = [
  { name: 'src/console/shellMarkup.ts', content: CONSOLE_SHELL_HTML },
  { name: 'src/console/runtime.js', content: runtimeSrc },
];

if (fs.existsSync(VIEW_RENDERER_PATH)) {
  sources.push({
    name: 'src/console/strangler/candidateViewRenderer.ts',
    content: fs.readFileSync(VIEW_RENDERER_PATH, 'utf8'),
  });
}

interface MissingRef {
  ident: string;
  file: string;
  line: number;
  expr: string;
}

const missing: MissingRef[] = [];
let totalHandlers = 0;

for (const src of sources) {
  const lines = src.content.split('\n');
  lines.forEach((line, idx) => {
    const attrRe = /\bon[a-z]+\s*=\s*"([^"]*)"/gi;
    let m: RegExpExecArray | null;
    while ((m = attrRe.exec(line)) !== null) {
      totalHandlers += 1;
      const expr = m[1]!;
      // Strip template interpolations, single-quoted strings, and object literal keys
      const cleaned = expr
        .replace(/\$\{[^}]*\}/g, ' ')
        .replace(/'[^']*'/g, ' ')
        .replace(/\{[^}]*\}/g, ' ');
      const identRe = /(?<![.\w$])([A-Za-z_$][\w$]*)/g;
      let im: RegExpExecArray | null;
      while ((im = identRe.exec(cleaned)) !== null) {
        const ident = im[1]!;
        if (!BUILTIN_KEYWORDS.has(ident) && !exposedOnWindow.has(ident)) {
          missing.push({ ident, file: src.name, line: idx + 1, expr });
        }
      }
    }
  });
}

if (missing.length > 0) {
  console.error(
    `[check-inline-handlers] FAIL: found ${missing.length} unexposed inline handler reference(s):`
  );
  for (const item of missing) {
    console.error(`  - ${item.ident} at ${item.file}:${item.line} -> ${item.expr}`);
  }
  process.exit(1);
}

console.log(
  `[check-inline-handlers] PASS: ${totalHandlers} inline handlers verified across ${sources.length} files (${exposedOnWindow.size} window exports).`
);
