# Substrate

> **First Principle: Anything an Agent cannot alter is its Environment.**  
> **第一性原理：Agent 无法改变的即是环境。**

**Substrate** is an immutable, single-binary Rust + embedded React 19 **Agent Environment Control Plane** that unifies MCP servers, rules, skills, hooks, and drift protection across multiple AI coding harnesses (**Claude Code**, **Codex CLI**, **Antigravity**, **OMP**, and **Pi Agent**) from a single declarative manifest (`~/.substrate/env.toml`).

---

## Why Substrate?

Modern AI coding agents scatter configs across incompatible JSON/TOML/YAML files (`~/.claude.json`, `~/.codex/config.toml`, `~/.gemini/antigravity/mcp_config.json`, `~/.omp/agent/mcp.json`, `~/.pi/agent/settings.json`), mix static configuration with high-frequency runtime state, silently ignore shadow configs, and can even modify their own guardrails.

Substrate solves this by enforcing a strict **Class A (Static Immutable) vs. Class B (Runtime Writable)** boundary:

- **Single Source of Truth (`~/.substrate/env.toml`)**: Declare MCP servers, rules, skills, profiles, guardrails, and drift policies once.
- **Content-Addressed Immutable Store (CAS)**: Managed payloads are stored read-only (`0555` dirs / `0444` files) in `~/.substrate/store/<sha256>` and projected transactionally.
- **Comment-Preserving Surgical Patching**: Uses `toml_edit` for TOML and surgical key-level JSON patching (e.g. managing only `mcpServers` in `~/.claude.json` while leaving `projects` and runtime caches untouched).
- **Real-Time Drift Guard & Circuit Breaker**: Parent-directory `inotify` watcher catches `write`, `chmod +w`, `atomic rename`, and `unlink+recreate`, auto-healing from CAS with a 5-heals/10s circuit breaker.
- **Exit-2 PreToolUse Guardrails & EROFS Sandbox**: Native `substrate hook-check` blocks self-modification, destructive filesystem commands, force pushes, and secret exfiltration with Exit Code 2; `substrate exec` wraps high-risk sessions in an unprivileged `unshare -r -m` read-only bind-mount sandbox.
- **Embedded React 19 Web Console**: Bundled directly into the ~11 MB binary via `rust-embed` (`http://127.0.0.1:4242`).
- **Magpie & `skills.sh` Coexistence**: Clean ownership split and coordination protocol with zero control-plane oscillation.

---

## Architecture

5-crate Rust workspace + embedded React 19 UI:

| Crate / Dir | Responsibility |
| :--- | :--- |
| `crates/substrate-core` | Manifest schema (`env.toml`), CAS `0555/0444` store, SQLite WAL snapshots & byte-level rollback, workspace/profile resolution |
| `crates/substrate-adapters` | Per-harness compilers (Claude, Codex, Antigravity, OMP, Pi), surgical JSON/TOML/YAML patchers, MCP JSON-RPC 2.0 probe, `doctor` & `audit` |
| `crates/substrate-guard` | Parent-dir `inotify` drift watcher, circuit breaker, native Exit-2 `hook-check` guardrail, `unshare -r -m` RO sandbox |
| `crates/substrate-server` | Localhost Axum REST + WebSocket API (`/api/*`, `/ws/events`) with `rust-embed` React 19 Web Console |
| `crates/substrate-cli` | Single-binary CLI entry point (`substrate`) + 28 integration/verification tests |
| `web/` | React 19 + Vite Web Console (6 tabs: Overview, Plan/Diff, MCP Health, Drift Events, Snapshots/Rollback, Doctor) |
| `docs/` | Design doc, 10 iterations × 20 specs (200 specs total), 2D showcase, and interactive Three.js 3D Mecha Bay Assembler |

### Interactive Visualizations

- **3D Cel-Shaded Mecha Bay Assembler & Per-Tool Manual**: Open [`docs/substrate-mecha-bay-3d.html`](docs/substrate-mecha-bay-3d.html) in any browser (100% offline, inlined Three.js) to inspect all 20 hardpoints, toggle loadouts (`Lean` / `Full` / `Hardened + EROFS`), monitor startup token budgets, and synthesize a live `env.toml`.
- **2D Interactive Showcase**: [`docs/substrate-showcase.html`](docs/substrate-showcase.html).

---

## Quickstart

### Build from Source

```bash
# 1. Build embedded React 19 Web Console (Bun or npm)
cd web && bun install && bun run build && cd ..

# 2. Build optimized single binary
cargo build --release
ln -sf "$(pwd)/target/release/substrate" ~/.local/bin/substrate
```

### 4-Step Workflow

```bash
# 1. Import existing local harness configs into ~/.substrate/env.toml
substrate init --import-local

# 2. Validate schema, secrets, and hook JSON
substrate validate

# 3. Preview 3-way diff across all harnesses (dry-run, no writes)
substrate plan

# 4. Snapshot + transactionally apply to all configured harnesses
substrate apply
```

### Daily Operations

```bash
# Start background inotify drift guard + embedded React Web Console (http://127.0.0.1:4242)
substrate daemon

# Healthcheck & live JSON-RPC 2.0 MCP probe (detects stdout pollution & latency)
substrate mcp --probe

# Inspect skills, token budget, and environment audit
substrate skills
substrate audit
substrate doctor

# Switch profiles (e.g., lean vs default)
substrate profile list
substrate profile use lean && substrate apply

# Generate Exit-2 PreToolUse guardrail hook & run high-risk sessions in RO sandbox
substrate hooks generate-guard
substrate exec -- claude

# Byte-level rollback to previous snapshot
substrate rollback
```

> Tip: Every command supports `--home /tmp/test-home` for isolated dry-run testing and `--json` for machine-readable output.

---

## Testing & Verification

```bash
cargo test --workspace
```

All **28 integration & adversarial verification tests** pass (0 warnings), covering CAS immutability, atomic rename drift healing, circuit-breaker stability, surgical JSON/TOML round-trips, Exit-2 guardrails, snapshot rollbacks, Web API endpoints, and `doctor` diagnostics.

---

## License

MIT
