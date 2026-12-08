<div align="center">

# PLINTH

**The Immutable Human-Agent Environment Control Plane & MCP Gateway**

One declarative `env.toml` → deterministic projection across **Claude Code**, **Codex CLI**, **Antigravity**, **OMP**, and **Pi** · zero-bloat 20-tool MCP Gateway · autonomous Skill vault & self-evolution · real-time Drift Guard · embedded 2D Avionics Console.

[![CI](https://github.com/BalderSKY/plinth/actions/workflows/ci.yml/badge.svg)](https://github.com/BalderSKY/plinth/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/BalderSKY/plinth?color=E64815)](https://github.com/BalderSKY/plinth/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-16181D.svg)](./LICENSE)
[![Rust](https://img.shields.io/badge/Built%20with-Rust%20%2B%20React%2019-E64815.svg)](#workspace-architecture)

**English** · [简体中文](./README.zh-CN.md) · [Quick Start](#-quick-start) · [UI Showcase](#-2d-avionics-console) · [20-Tool MCP Gateway](#-20-tool-autonomous-mcp-gateway) · [Security Model](#-security-model)

<br />

<img src="./docs/assets/hero-braun-light.webp" alt="Plinth 2D Avionics Console — Braun Alabaster Studio" width="100%" />

*Plinth Web Console (`02 · Braun Alabaster Studio`) — live 5-harness capability matrix, token budget HUD, real-time Drift Guard oscilloscope, and progressive L2/L3 inspector embedded inside a single Rust binary.*

</div>

---

## Why Plinth?

If you run multiple AI coding harnesses (**Claude Code**, **Codex CLI**, **Antigravity**, **OMP**, **Pi**), your machine quickly turns into configuration quicksand:

| Pain Point | Hand-Edited Configs | **Plinth** |
| :--- | :--- | :--- |
| **Startup Context Bloat** | Eagerly loading 5–8 MCP servers burns 15k–30k tokens before you type a word | **KV-Cache Prefix-Stable Gateway**: keep `hotbar` tiny while all enabled MCPs stay 100% callable on demand (`0` extra startup tokens) |
| **Config Drift & Corruption** | Stray CLIs overwrite `.claude.json` / `config.toml` or silently drop rules | **Dual-Track Projection**: Class A `0444` read-only CAS symlinks + Class B CST-preserving field patches + real-time Drift Guard with circuit breakers |
| **Skill Fragmentation** | Skills scattered across `~/.claude`, `~/.codex`, `~/.agents`; slash commands vanish | **Multi-Harness Skill Vault**: 180+ skills searchable & readable on demand, active slash skills synced across all 4 harnesses with zero duplicate warnings |
| **Blind Agent Self-Mods** | Agents edit host configs directly with no rollback or secret checks | **Time-Bounded Session Leases & Guardrails**: read-only TTL leases, exit-2 `PreToolUse` hooks, automatic snapshots, and byte-exact `plinth rollback` |
| **Heavy External Dependencies** | Docker / Node / Postgres stacks just to manage local configs | **Single Rust Binary** (~17 MB) with bundled SQLite WAL + embedded 2D React/Vite console |

---

## 2D Avionics Console

Embedded directly into the `plinth` binary via `rust-embed` (zero Three.js, zero external server dependencies, `< 10ms` live sync over `/api/v1/*` + `/ws/events`, **10 curated light & dark industrial themes**):

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="./docs/assets/cockpit-crimson-dark.webp" alt="Plinth Dark Mode — Babylonia Crimson Carbon with 3-pane Diff, Live WebSocket & Snapshot Time-Machine" width="100%" />
      <p align="center"><b>01 · Babylonia Crimson Carbon (Dark Avionics)</b><br /><sub>Live 3-pane bottom bay: Expected vs Disk SHA Diff · Real-Time WebSocket Stream · Atomic Snapshot Time-Machine</sub></p>
    </td>
    <td width="50%" valign="top">
      <img src="./docs/assets/launchpad-studio.webp" alt="Plinth Prompt Launchpad and Custom /xxx Slash Command Drawer" width="100%" />
      <p align="center"><b>Prompt Launchpad &amp; Zero-Tax <code>/xxx</code> Drawer</b><br /><sub>Assemble high-signal prompts with guardrail chips, inspect repo governance across 29+ workspaces, and dispatch directly to your CLI</sub></p>
    </td>
  </tr>
</table>

---

## Architecture

```mermaid
flowchart LR
    M["~/.plinth/env.toml<br/>Single Source of Truth"] --> E["ProjectionEngine"]
    E -->|"Class A · 0444 RO CAS Symlink"| A["Rules · Hooks · MCP JSON<br/>CLAUDE.md · AGENTS.md · settings.json"]
    E -->|"Class B · Lossless CST Patch"| B["Shared Runtime Files<br/>~/.claude.json · ~/.codex/config.toml"]
    E -->|"Multi-Harness Skill Vault"| V["~/.agents/skills-vault/<br/>→ Agy · Claude · Codex · OMP"]

    G["Plinth Daemon<br/>127.0.0.1:4242"] --> W["DriftGuard Watcher<br/>Auto-Heal + Circuit Breaker"]
    G --> UI["Embedded 2D Console<br/>/api/v1/* + /ws/events<br/>Loopback-Only CORS"]

    MCP["plinth mcp-serve<br/>20-Tool Concurrent Gateway"] --> DS["Downstream MCP Pool<br/>Per-(server, cwd) Isolation<br/>3s Parallel Probe + 30s Cooldown"]
    MCP --> DB["SQLite WAL StateDb<br/>Snapshots · Leases · Working-Set Traces"]
```

---

## 20-Tool Autonomous MCP Gateway

Expose **one** entry (`plinth mcp-serve`) to Claude Code, Codex, Antigravity, and OMP. Agents gain full self-service capability without polluting your startup context:

- **Targeted On-Demand MCP Proxy**: `plinth_tool_search` (instant server-targeted lookup without cold-starting unrelated servers) · `plinth_tool_invoke` (supports per-`(server, cwd)` process isolation and auto `--repo` injection for `aoci`)
- **Autonomous Skill Discovery & Self-Evolution**: `plinth_skill_search` (searches all active + vaulted skills) · `plinth_skill_read` (0-startup-tax reads with cross-harness `StateDb` telemetry that auto-queues promotion proposals on cold-miss thrashing) · `plinth_skill_evolve` (creates/iterates vaulted `SKILL.md` with YAML frontmatter, plaintext secret, and security scanning + atomic activation)
- **Equipment, Leases & Rollback**: `plinth_status` · `plinth_plan` · `plinth_mcp_list` · `plinth_mcp_probe` · `plinth_skills_list` · `plinth_profile_list` · `plinth_equip_mcp` (default `persist=false` TTL `read_only` lease) · `plinth_switch_profile` · `plinth_toggle_skill` · `plinth_rollback`
- **Marketplace & Multi-Repo Governance**: `plinth_market_search` · `plinth_market_install` · `plinth_workspace_inspect` · `plinth_workspace_bootstrap` · `plinth_workspace_aoci`

---

## Quick Start

### Install (Linux & macOS — `x86_64` / `arm64`)

```bash
curl -fsSL https://raw.githubusercontent.com/BalderSKY/plinth/main/install.sh | sh
```

Or build from source (Rust stable + Bun):

```bash
cd web && bun install --frozen-lockfile && bun run build
cd .. && cargo install --path crates/plinth-cli
```

### Initialize, Project & Launch Console

```bash
# 1. Import existing local harness configs into ~/.plinth/env.toml (plaintext secrets auto-sanitized)
plinth init --import-local

# 2. Validate, preview diff, and apply deterministic projections
plinth validate
plinth plan
plinth apply

# 3. Audit startup token budget, skill hygiene, hooks, and shadow configs
plinth audit
plinth doctor

# 4. Launch Drift Guard + Embedded 2D Web Console at http://127.0.0.1:4242
plinth daemon --auto-port
```

<details>
<summary><b>Run permanently via <code>systemd --user</code> (Linux / WSL2)</b></summary>

```bash
mkdir -p ~/.config/systemd/user
plinth service systemd --addr 127.0.0.1:4242 > ~/.config/systemd/user/plinth.service
systemctl --user daemon-reload && systemctl --user enable --now plinth.service
```

</details>

<details>
<summary><b>Migrating from legacy <code>substrate</code> or pre-v1.0 <code>env.toml</code></b></summary>

Plinth transparently falls back to `~/.substrate` if `~/.plinth` does not exist yet (and honors `SUBSTRATE_WEB_TOKEN` / `SUBSTRATE_DATA_DIR` fallbacks). To migrate legacy flat keys into canonical v1.0 `[budget]` and `[agent]` sections (with automatic `.pre-v1.bak` backup):

```bash
plinth migrate --dry-run
plinth migrate
```

</details>

---

## Security Model

Plinth treats local AI infrastructure as a high-trust boundary and enforces **Defense-in-Depth**:

- **Loopback-Only Web API & Anti-CSRF**: `plinth daemon` binds to `127.0.0.1`, restricts CORS strictly to loopback origins (`127.0.0.1`, `localhost`, `[::1]`), and rejects cross-origin `Origin` headers on write endpoints with `403 Forbidden`. Set `PLINTH_WEB_TOKEN` to require `Authorization: Bearer` / `x-plinth-token` authentication on all write routes.
- **Confused-Deputy & Supply-Chain Guards**: Unpinned `npx`/`uvx` runners, `write` lease escalations, and attempts to overwrite `protected_mcps` automatically downgrade into human-approval proposals.
- **Native Exit-2 Guardrails (`plinth hook-check`)**: Deterministic `PreToolUse` evaluator blocking destructive filesystem commands, force pushes, config self-modification, and secret exfiltration with exact exit code `2`.
- **Kernel-Level Read-Only Sandbox (`plinth exec`)**: Unprivileged Linux `unshare -r -m` bind-mount read-only execution for Class A assets, backed by byte-exact `plinth rollback`.

---

## Optional Integrations

Plinth works completely standalone with Claude Code, Codex CLI, Antigravity, OMP, and Pi. When detected on your machine, it also provides optional zero-config integration with:

- **AOCI** — per-repository `--repo <cwd>` gateway process isolation & `plinth workspace aoci` lifecycle commands
- **Matt Pocock Skills / pstack** — non-destructive repo scaffolding via `plinth workspace bootstrap --matt`
- **Magpie** — read-only coexistence & overlap detection in `plinth doctor` / `plinth audit`

---

## Workspace Architecture

| Crate | Responsibility |
| :--- | :--- |
| `plinth-core` | `env.toml` v1.0 schema & migration, SQLite WAL `StateDb`, `0555`/`0444` CAS store, working-set trace mining |
| `plinth-adapters` | `HarnessAdapter` registry, `ProjectionEngine`, multi-harness skill vault sync/search/read/evolve, hooks linter, doctor, audit, bundle, workspaces |
| `plinth-guard` | `notify` DriftGuard watcher, debounce, oscillation circuit breakers, Linux `unshare` RO sandbox |
| `plinth-runtime` | Concurrent 20-tool Agent MCP Server (`plinth mcp-serve`) & per-`(server, cwd)` multiplexing gateway |
| `plinth-server` | Axum `/api/v1/*` + `/ws/events` server (loopback CORS guard) & `rust-embed` 2D Web Console |
| `plinth-cli` | Single `plinth` binary entrypoint + 58 end-to-end & adversarial integration tests |

---

## Documentation & License

- [README.zh-CN.md](./README.zh-CN.md) — 简体中文完整说明
- [CONTEXT.md](./CONTEXT.md) — Canonical domain glossary & runtime invariants
- [docs/v1.0-spec.md](./docs/v1.0-spec.md) — v1.0 product & architecture specification
- [docs/api-v1.schema.json](./docs/api-v1.schema.json) — Machine-checked `/api/v1/*` JSON Schema
- [LICENSE](./LICENSE) — MIT © 2026 BalderSKY
