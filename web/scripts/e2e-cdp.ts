/**
 * Reusable headless Chromium CDP end-to-end verification runner for Plinth Web Console.
 *
 * Usage:
 *   bun run test:e2e
 *   bun run test:e2e -- --url http://127.0.0.1:4242
 *
 * Verifies:
 *   1. Zero uncaught Runtime exceptions & zero console.error logs
 *   2. Real DOM click on a Skill row opens the right progressive-disclosure drawer with L2 .md-doc sections
 *   3. Built-in 16/16 E2E self-check passes across scenario switches
 */

import { spawn } from 'bun';
import fs from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';

interface CliOpts {
  url: string;
  timeoutMs: number;
}

function parseArgs(argv: string[]): CliOpts {
  let url = process.env.PLINTH_URL || 'http://127.0.0.1:4242';
  let timeoutMs = 25_000;
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === '--url' && argv[i + 1]) url = argv[++i]!;
    else if (a === '--timeout' && argv[i + 1]) timeoutMs = Number(argv[++i]) || 25_000;
  }
  return { url: url.replace(/\/+$/, ''), timeoutMs };
}

function findChromeBinary(): string {
  const candidates = [
    process.env.PLINTH_CHROME_BIN,
    path.join(
      os.homedir(),
      '.cache/ms-playwright/chromium_headless_shell-1255/chrome-headless-shell-linux64/chrome-headless-shell'
    ),
    '/usr/bin/google-chrome',
    '/usr/bin/chromium',
    '/usr/bin/chromium-browser',
  ].filter(Boolean) as string[];

  for (const c of candidates) {
    if (fs.existsSync(c)) return c;
  }
  // Fallback glob in ~/.cache/ms-playwright
  const pwRoot = path.join(os.homedir(), '.cache/ms-playwright');
  if (fs.existsSync(pwRoot)) {
    for (const entry of fs.readdirSync(pwRoot)) {
      if (entry.startsWith('chromium_headless_shell-')) {
        const bin = path.join(pwRoot, entry, 'chrome-headless-shell-linux64/chrome-headless-shell');
        if (fs.existsSync(bin)) return bin;
      }
    }
  }
  throw new Error('No headless Chromium binary found; set PLINTH_CHROME_BIN');
}

async function getFreePort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const srv = net.createServer();
    srv.unref();
    srv.on('error', reject);
    srv.listen(0, '127.0.0.1', () => {
      const addr = srv.address();
      const port = typeof addr === 'object' && addr ? addr.port : 9239;
      srv.close(() => resolve(port));
    });
  });
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  const chromeBin = findChromeBinary();
  const port = await getFreePort();

  const hardTimer = setTimeout(() => {
    console.error(`[e2e-cdp] Timed out after ${opts.timeoutMs}ms`);
    process.exit(124);
  }, opts.timeoutMs);

  // IMPORTANT: stderr MUST remain "pipe" (not "ignore") so chrome-headless-shell binds CDP reliably on WSL2/Linux.
  const proc = spawn(
    [
      chromeBin,
      `--remote-debugging-port=${port}`,
      '--no-sandbox',
      '--disable-gpu',
      '--window-size=1440,900',
      'about:blank',
    ],
    { stdout: 'ignore', stderr: 'pipe' }
  );

  try {
    let wsUrl: string | null = null;
    for (let i = 0; i < 60; i++) {
      try {
        const r = await fetch(`http://127.0.0.1:${port}/json/list`);
        const targets = (await r.json()) as Array<{ type: string; webSocketDebuggerUrl?: string }>;
        const page = targets.find(t => t.type === 'page');
        if (page?.webSocketDebuggerUrl) {
          wsUrl = page.webSocketDebuggerUrl;
          break;
        }
      } catch {
        // retry until DevTools endpoint binds
      }
      await Bun.sleep(150);
    }
    if (!wsUrl) throw new Error(`CDP endpoint did not become ready on port ${port}`);

    const ws = new WebSocket(wsUrl);
    await new Promise((res, rej) => {
      ws.onopen = res;
      ws.onerror = rej;
    });

    let seq = 1;
    const pending = new Map<number, { resolve: (v: unknown) => void; reject: (e: Error) => void }>();
    const exceptions: string[] = [];
    const consoleErrors: string[] = [];

    ws.onmessage = ev => {
      const msg = JSON.parse(String(ev.data));
      if (msg.id && pending.has(msg.id)) {
        const { resolve, reject } = pending.get(msg.id)!;
        pending.delete(msg.id);
        if (msg.error) reject(new Error(JSON.stringify(msg.error)));
        else resolve(msg.result);
      } else if (msg.method === 'Runtime.exceptionThrown') {
        exceptions.push(
          msg.params.exceptionDetails.exception?.description || msg.params.exceptionDetails.text
        );
      } else if (msg.method === 'Runtime.consoleAPICalled' && msg.params.type === 'error') {
        consoleErrors.push(
          msg.params.args.map((a: { value?: unknown; description?: string }) => a.value ?? a.description).join(' ')
        );
      }
    };

    const cdp = (method: string, params: Record<string, unknown> = {}) =>
      new Promise<Record<string, unknown>>((resolve, reject) => {
        const id = seq++;
        pending.set(id, { resolve: resolve as (v: unknown) => void, reject });
        ws.send(JSON.stringify({ id, method, params }));
      });

    const evalJs = async <T = unknown>(expression: string): Promise<T> => {
      const r = await cdp('Runtime.evaluate', {
        expression,
        awaitPromise: true,
        returnByValue: true,
      });
      const exc = r.exceptionDetails as
        | { exception?: { description?: string }; text?: string }
        | undefined;
      if (exc) throw new Error(exc.exception?.description || exc.text || 'Runtime.evaluate failed');
      return (r.result as { value?: T })?.value as T;
    };

    await cdp('Page.enable');
    await cdp('Runtime.enable');

    async function probe(targetUrl: string) {
      await cdp('Page.navigate', { url: targetUrl });
      for (let i = 0; i < 40; i++) {
        const count = await evalJs<number>(
          `document.querySelectorAll('#center-stage tr[data-row-name]').length`
        );
        if (count > 0) break;
        await Bun.sleep(150);
      }
      await Bun.sleep(200);

      await evalJs(`
        window.selectDomain("skill");
        const rows = [...document.querySelectorAll("#center-stage tr[data-row-name]")];
        const row = rows.find(r => r.getAttribute("data-row-name") === "brainstorming") || rows[0];
        if (row) row.click();
      `);
      await Bun.sleep(350);

      const liveRightTitle = await evalJs<string>(
        `document.getElementById("right-title")?.textContent?.trim() || ""`
      );
      const liveMdDocs = await evalJs<number>(
        `document.querySelectorAll("#right-body .md-doc").length`
      );
      const rightOpen = await evalJs<boolean>(
        `!document.getElementById("right-surface")?.classList.contains("collapsed")`
      );

      // Verify Workspaces visual control plane loads live discovered repos & 6-dim inspector
      await evalJs(`window.selectDomain("workspaces");`);
      for (let i = 0; i < 30; i++) {
        const wsCount = await evalJs<number>(
          `document.querySelectorAll('#center-stage [data-workspace-id]').length`
        );
        if (wsCount > 0) break;
        await Bun.sleep(150);
      }
      const wsRows = await evalJs<number>(
        `document.querySelectorAll('#center-stage [data-workspace-id]').length`
      );
      await evalJs(`
        const wsRow = document.querySelector('#center-stage [data-workspace-id="platy"]') || document.querySelector('#center-stage [data-workspace-id]');
        if (wsRow) wsRow.click();
      `);
      await Bun.sleep(200);
      const wsRightTitle = await evalJs<string>(
        `document.getElementById("right-title")?.textContent?.trim() || ""`
      );

      // Verify Prompt Launchpad cockpit + /xxx slash command cheatsheet drawer
      await evalJs(`window.selectDomain("launchpad");`);
      await Bun.sleep(250);
      const lpPreviewLen = await evalJs<number>(
        `(document.getElementById("pl-preview-pre")?.textContent || "").length`
      );
      const lpRightTitle = await evalJs<string>(
        `document.getElementById("right-title")?.textContent?.trim() || ""`
      );
      await evalJs(`window.selectDomain("all");`);

      await evalJs(`
        window.loadScenario("agent_coop_leases");
        window.loadScenario("drift_breaker_crisis");
        window.runBuiltInE2ESelfCheck();
      `);
      await Bun.sleep(300);

      return evalJs<{
        rightOpen: boolean;
        liveRightTitle: string;
        liveMdDocs: number;
        wsRows: number;
        wsRightTitle: string;
        lpPreviewLen: number;
        lpRightTitle: string;
        e2eBadge: string;
      }>(`({
        rightOpen: ${JSON.stringify(rightOpen)},
        liveRightTitle: ${JSON.stringify(liveRightTitle)},
        liveMdDocs: ${liveMdDocs},
        wsRows: ${wsRows},
        wsRightTitle: ${JSON.stringify(wsRightTitle)},
        lpPreviewLen: ${lpPreviewLen},
        lpRightTitle: ${JSON.stringify(lpRightTitle)},
        e2eBadge: document.getElementById("dock-e2e-badge")?.textContent?.trim() || "",
      })`);
    }

    const result = await probe(`${opts.url}/`);

    ws.close();
    console.log(JSON.stringify({ result, exceptions, consoleErrors }, null, 2));

    if (exceptions.length > 0 || consoleErrors.length > 0) {
      throw new Error(`Browser errors detected: exceptions=${exceptions.length}, consoleErrors=${consoleErrors.length}`);
    }
    if (!result.rightOpen || result.liveMdDocs <= 0) {
      throw new Error('Right progressive-disclosure drawer failed to open or render Markdown');
    }
    if (result.wsRows <= 0 || !result.wsRightTitle.includes('仓库治理')) {
      throw new Error(`Workspaces UI failed: rows=${result.wsRows}, title=${result.wsRightTitle}`);
    }
    if (result.lpPreviewLen <= 20 || !result.lpRightTitle.includes('/xxx')) {
      throw new Error(`Launchpad UI failed: previewLen=${result.lpPreviewLen}, title=${result.lpRightTitle}`);
    }
    if (result.e2eBadge !== '16/16') {
      throw new Error(`Expected built-in E2E self-check 16/16, got ${result.e2eBadge}`);
    }

    console.log('[e2e-cdp] PASS');
  } finally {
    clearTimeout(hardTimer);
    proc.kill();
  }
}

main().catch(err => {
  console.error('[e2e-cdp] FAIL:', err instanceof Error ? err.message : String(err));
  process.exit(1);
});
