# Plinth

Plinth is an immutable environment control plane that compiles a single declarative manifest into isolated configurations across multiple AI coding harnesses, while governing drift, rollbacks, and human-agent collaboration.

## Language

### Configuration & Compilation

**Manifest**:
The single declarative source of truth defining a user's capabilities (MCP servers and skills), rules, hooks, profiles, budgets, and agent collaboration policies.
_Avoid_: Config file, spec file, loadout file

**Capability**:
A managed MCP server or skill declared in a manifest or granted via session lease, with lifecycle status (`active`, `disabled`, or `leased`) and optional `pinned` or `quarantined` flags.
_Avoid_: Equipment, loadout item, module, plugin

**Profile**:
A named, composable environment preset within a manifest that selects which MCP servers, skills, and rules are active for a given workflow or workspace.
_Avoid_: Set, equipment set, blueprint, loadout

**Harness**:
An external AI coding client or runtime (such as Claude Code or Codex) whose local configuration files are managed by Plinth.
_Avoid_: Host, client, editor, target tool

**Projection**:
The deterministic compilation of a manifest and active profile into the native configuration files expected by each target harness.
_Avoid_: Sync, deploy, export

### Runtime Integrity & History

**Drift**:
Any out-of-band divergence between a harness's live configuration on disk and the last applied projection.
_Avoid_: Desync, conflict, corruption

**Snapshot**:
An immutable, restorable point-in-time record of the manifest and managed harness state used for atomic rollback.
_Avoid_: Generation (internal mechanism only), backup, checkpoint

**Budget**:
The declared upper bounds on startup context tokens and active tool count used to detect environment bloat before it degrades agent performance.
_Avoid_: Weight, encumbrance, load

### Human-Agent Collaboration

**Session Lease**:
A time-bounded, non-persistent grant allowing an agent to mount an MCP server temporarily without mutating the permanent manifest unless explicitly promoted.
_Avoid_: Temp equip, ephemeral tool, hot-mount

**Proposal**:
A pending, non-destructive change request submitted by an agent under propose-only policy that requires explicit human approval before modifying the manifest.
_Avoid_: Draft, PR, pending edit

## Web Console & Runtime Gotchas

- **Embedded vs live disk UI**: `plinth-server` embeds `web/dist` via `rust-embed` at compile time. During frontend iteration, pass `--web-dir web/dist` (or `PLINTH_WEB_DIR=web/dist`) to `plinth daemon` so changes serve immediately without recompiling Rust; rebuild the release binary before final verification.
- **Daemon restart**: Terminate running instances with `pkill -x plinth` (exact process name) so shell wrappers are unaffected.
- **Deep Modules (Strangler Retired)**: All 6 extracted console modules (`workbench`, `document`, `catalog`, `simulator`, `telemetryFx`, `viewRenderer`) in `web/src/console/strangler/` now run exclusively on strictly-typed TypeScript implementations; all 6 `legacy*.js` files and dual-mode Shadow glue have been physically retired.
- **KV-Cache Prefix Stability & Confused Deputy Defense**: `[gateway].prefix_stable_mode` defaults to `true` (suppresses mid-session `notifications/tools/list_changed` so LLM KV-Cache prefixes are never invalidated; dynamic tools stay callable via `plinth_tool_search`/`plinth_tool_invoke`). Under `[agent_api]`, unpinned external packages and `write`/privileged escalations are forcibly downgraded to human-approval `agent_proposals` even in `direct_apply` mode.
- **Headless Chromium E2E**: Run `bun run test:e2e` instead of ad-hoc CDP scripts; keep `stderr: "pipe"` when spawning `chrome-headless-shell` on WSL2/Linux so DevTools binds reliably.
