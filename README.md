# Plinth v1.0

**Immutable Human-Agent Environment Control Plane & MCP Gateway** — compile a single declarative `env.toml` manifest into deterministic configurations across AI coding harnesses, guard against out-of-band drift with atomic CAS snapshots, and let Agents autonomously discover, lease, and evolve MCP tools and Skills under strict security guardrails.

> Single Rust binary · Zero external runtime dependencies · Embedded 2D Web Console (`~90 kB` gzipped) · MIT Licensed

## Why Plinth?

Running multiple AI coding CLIs (**Claude Code**, **Codex CLI**, **Antigravity**, **OMP**, **Pi**) quickly causes config drift, duplicated skills, plaintext secret leaks, and startup context bloat from dozens of eager MCP servers.

Plinth gives your machine one immutable foundation (`~/.plinth/env.toml`):

- **Dual-Track Deterministic Projection**:
  - **Class A (Immutable)**: Content-addressed `0444` read-only symlinks in `~/.plinth/store/` so stray tools cannot silently corrupt managed rules, hooks, or MCP configs.
  - **Class B (Lossless Field Patch)**: Key-order-preserving JSON and CST-preserving TOML patching (`toml_edit`) that keeps comments and unmanaged runtime tables intact — and refuses to overwrite malformed files.
- **Hybrid Hot-Swap MCP Gateway (`plinth mcp-serve`, 20 tools)**:
  - **KV-Cache Prefix-Stable by default** (`prefix_stable_mode = true`): keep startup tool lists minimal (`hotbar`) while giving Agents full on-demand access to every enabled MCP server via `plinth_tool_search` and `plinth_tool_invoke` (with per-`(server, cwd)` process isolation).
  - **Autonomous Skill Discovery & Self-Evolution**: `plinth_skill_search` (searches active + vaulted skills), `plinth_skill_read` (on-demand reads with cross-harness telemetry into SQLite `StateDb`), and `plinth_skill_evolve` (creates/updates vaulted skills with frontmatter, secret, and security scanning + atomic snapshots).
  - **Session Leases & Proposals**: Agents mount time-bounded `read_only` MCP leases (`persist = false`) without mutating `env.toml`; unpinned runners and privilege escalations automatically downgrade to human approval proposals.
- **Multi-Harness Skill Vault Sync**: Projects active skills from `~/.agents/skills-vault/` across `~/.agents/skills`, `~/.claude/skills`, `~/.codex/skills`, and `~/.omp/agent/skills` with canonical symlink deduplication (zero duplicate warnings).
- **Real-Time Drift Guard & Atomic Rollback**: `notify` watcher with tiered policy precedence, oscillation circuit breakers, and byte-exact rollback (`plinth rollback`).
- **Native PreToolUse Guardrails (`plinth hook-check`)**: Deterministic exit-2 interceptor blocking destructive filesystem commands, force pushes, self-modification, and secret exfiltration.
- **Embedded 2D Avionics Console**: 10 light/dark themes (default `braun-alabaster`), live `/api/v1/*` + `/ws/events` sync, optimistic concurrency (`409 REVISION_CONFLICT`), Workspaces Governance, and Prompt Launchpad.

## Quick Start

### Install (Linux & macOS)

```bash
curl -fsSL https://raw.githubusercontent.com/BalderSKY/plinth/main/install.sh | sh
```

Or build from source (requires Rust stable + Bun):

```bash
cd web && bun install --frozen-lockfile && bun run build
cd .. && cargo install --path crates/plinth-cli
```

### Initialize & Run

```bash
# Import existing local harness configs into ~/.plinth/env.toml (secret-sanitized)
plinth init --import-local

# Validate, preview diff, and apply deterministic projections
plinth validate
plinth plan
plinth apply

# Audit startup token budget, skill bloat, hooks, and shadow configs
plinth audit
plinth doctor

# Start Drift Guard + embedded 2D Web Console (http://127.0.0.1:4242)
plinth daemon --auto-port

# Or run as a systemd --user service (Linux / WSL2)
plinth service systemd --addr 127.0.0.1:4242 > ~/.config/systemd/user/plinth.service
systemctl --user daemon-reload && systemctl --user enable --now plinth.service
```

### Migrating from Legacy `substrate` / Pre-v1.0 Manifests

Plinth transparently falls back to `~/.substrate` if `~/.plinth` does not exist yet (and honors `SUBSTRATE_WEB_TOKEN` / `SUBSTRATE_DATA_DIR` fallbacks). To convert legacy flat fields to canonical v1.0 grouped `[budget]` and `[agent]` tables (with automatic `.pre-v1.bak` backup):

```bash
plinth migrate --dry-run
plinth migrate
```

## Security Model (Defense-in-Depth)

- **Loopback-Only Web API**: `plinth daemon` binds to `127.0.0.1` by default, restricts CORS strictly to loopback origins (`127.0.0.1` / `localhost` / `[::1]`), and rejects cross-origin `Origin` headers on write endpoints with `403 Forbidden`. Set `PLINTH_WEB_TOKEN` to require bearer / `x-plinth-token` authentication on all write routes.
- **Guardrails + Atomic Rollback**: `plinth hook-check` and `plinth_skill_evolve` provide deterministic static checks, plaintext secret rejection, audit trails, and byte-exact rollback snapshots. Treat static checks as defense-in-depth alongside OS-level isolation (`plinth exec` unprivileged Linux RO bind-mount sandbox).

## Optional Integrations

Plinth works standalone with Claude Code, Codex CLI, Antigravity, OMP, and Pi. When present on the host, it also offers optional zero-config integration with:
- **AOCI** (`plinth workspace aoci` / per-repo `--repo <cwd>` gateway isolation)
- **Matt Pocock Skills / pstack** (`plinth workspace bootstrap --matt`)
- **Magpie** (read-only coexistence & overlap detection in `plinth doctor` / `plinth audit`)

## Workspace Architecture

| Crate | Responsibility |
| :--- | :--- |
| `plinth-core` | Domain types, `env.toml` v1.0 schema & migration, SQLite WAL `StateDb`, `0555`/`0444` CAS store, working-set trace mining |
| `plinth-adapters` | `HarnessAdapter` trait & registry, `ProjectionEngine`, skills vault sync/search/read/evolve, hooks linter, doctor, audit, bundle, workspaces |
| `plinth-guard` | Filesystem `DriftGuard` watcher, debounce, circuit breakers, Linux `unshare` RO sandbox |
| `plinth-runtime` | Concurrent 20-tool Agent MCP Server (`plinth mcp-serve`) & Multiplexing Gateway (`gateway`) |
| `plinth-server` | Axum `/api/v1/*` + `/ws/events` API server (loopback CORS guard) & embedded 2D `web/dist` console |
| `plinth-cli` | Single `plinth` binary entrypoint |

## Documentation & License

- [CONTEXT.md](./CONTEXT.md) — Canonical domain glossary & runtime traps
- [docs/v1.0-spec.md](./docs/v1.0-spec.md) — v1.0 product & architecture specification
- [docs/api-v1.schema.json](./docs/api-v1.schema.json) — Machine-checked `/api/v1/*` JSON Schema
- [LICENSE](./LICENSE) — MIT License
