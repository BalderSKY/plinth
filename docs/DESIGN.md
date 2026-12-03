# Substrate — Immutable Agent Environment Control Plane (Phase 1 Design Spec)

> **First Principle:** *"Whatever an Agent cannot change IS its environment."*
> Substrate is a single-binary (Rust + embedded React Web UI) declarative control plane, tamper/drift guard, and audit console for multi-agent coding environments.

---

## 1. Evidence-Backed Architectural Decisions

All core mechanisms in this specification are grounded in empirical probes executed against real local harnesses (`claude`, `codex`, `agy`, `pi`, `omp`, `magpie`) on WSL2 (`Linux 6.18.58.1`, `ext4`):

1. **Dual-Track Projection Model (Replaces naive `0444` locking)**
   - *Observed failure of plain `0444`*: `claude`, `codex`, and `magpie` write configs via atomic `write-temp -> rename()` in the parent directory, silently bypassing `0444` file permissions.
   - **Class A (Pure Static Environment Assets)** — `~/.claude/settings.json`, `~/.codex/hooks.json`, `~/.codex/AGENTS.md`, `~/.gemini/config/{mcp_config,hooks,config}.json`, `~/.gemini/settings.json`, `~/.omp/agent/{mcp.json,AGENTS.md,RULES.md,APPEND_SYSTEM.md}`, `~/.agents/skills/*`:
     - Stored in a Content-Addressed Read-Only Store (`~/.substrate/store/<sha256>`, dir `0555`, files `0444`).
     - Projected as **symlinks** into harness directories. Real harnesses resolve symlinks before temp-file creation and are immediately blocked by `EACCES` on `0555` store dirs, while leaving harness dirs (`0755`) writable for SQLite/session caches.
     - Protected by `notify` (`inotify`) watching both parent dirs and store dir: detects & heals `chmod +w`, `atomic rename`, `unlink+recreate`, and `symlink swap` in ~1ms.
   - **Class B (Shared / Mixed Files)** — `~/.claude.json`, `~/.codex/config.toml`, `~/.pi/agent/settings.json`:
     - Kept writable so harness runtime state (`projects`, `tui`, `hooks.state`, `seenNotifications`, `lastChangelogVersion`) and `magpie` model routing (`model*`, `openai_base_url`, `[model_providers.*]`, `defaultModel`, `defaultProvider`) operate without errors.
     - Protected by **Field-Level Ownership**: Substrate computes canonical SHA-256 hashes *only* over its owned subtrees (`mcpServers`, `mcp_servers`, `sandbox_workspace_write`, etc.).
     - Uses lossless Surgical Patchers (`toml_edit` CST for TOML preserving `# magpie:` comments & 27+ tables; `serde_json` with `preserve_order` for strict JSON).
     - `notify` guard ignores non-owned field writes (`heals = 0`) and heals owned subtree tampering in ~1ms while preserving concurrent `magpie` & runtime edits.
   - **Optional Hard-Sandbox Mode (`substrate exec -- <cmd>`)**:
     - Uses WSL2-verified unprivileged `unshare -r -m` + `mount --bind -o ro` for kernel-enforced `EROFS` on Class A targets during high-risk sessions.

2. **Strict Control-Plane Coexistence with `magpie`**
   - `magpie` exclusively owns the **Supply Layer** (model selection, OAuth/account pools, gateway `127.0.0.1:3425`, `[model_providers.*]`, `defaultModel`/`defaultProvider`).
   - `substrate` exclusively owns the **Environment Layer** (MCP server declarations, Skills, Rules/Instructions, Hooks, Sandbox constraints).
   - `substrate` monitors `~/.config/magpie/library.json` and alerts in `audit` / Web UI if `magpie library` is ever enabled for overlapping domains; the drift guard includes a self-write debounce window and an oscillation circuit breaker.

3. **Codex `hooks.json` Trust Synchronization**
   - When Substrate projects `~/.codex/hooks.json`, it can optionally report or inspect Codex's `[hooks.state.*]` `trusted_hash` entries in `~/.codex/config.toml` during `audit` so hook updates never silently stall.

---

## 2. Cargo Workspace & Crate Boundaries

Single binary output: `substrate` (CLI + Daemon + embedded Web Console via `rust-embed`).

```text
substrate/
├── Cargo.toml                  # Workspace root
├── docs/DESIGN.md              # This specification
├── web/                        # React + Vite + Tailwind Web Console (built -> web/dist)
└── crates/
    ├── substrate-core/         # Manifest (env.toml), CAS Store, Dual-Track Planner/Applier,
    │                           # Rollback snapshots, SQLite state/audit DB, Context Budget & Audit
    ├── substrate-adapters/     # 5 Harness Adapters (claude, codex, antigravity, pi, omp)
    │                           # + Surgical Patchers (toml_edit, serde_json preserve_order)
    │                           # + Magpie read-only supply inspector
    ├── substrate-guard/        # notify (inotify) real-time Class A & Class B drift watcher,
    │                           # auto-heal engine, oscillation circuit breaker, unshare exec
    ├── substrate-server/       # Axum HTTP/WebSocket API + rust-embed Web UI static server
    └── substrate-cli/          # Clap CLI entrypoint (`substrate` binary)
```

---

## 3. Declarative Manifest (`~/.substrate/env.toml`) & Profiles

```toml
version = 1
active_profile = "default"

[drift]
mode = "auto_heal"              # auto_heal | alert_only
circuit_breaker_max_heals = 5
circuit_breaker_window_secs = 10

[mcp_servers.codegraph]
command = "/home/dev/.local/bin/codegraph-server"
args = ["--connect", "--profile", "graph"]
harnesses = ["claude", "codex", "antigravity", "omp"]

[rules.global]
source = "rules/global.md"
harnesses = ["codex", "omp"]

[hooks.claude]
source = "hooks/claude-settings.json"

[skills]
store_dir = "~/.agents/skills"
enabled = ["*"]

[profiles.minimal]
mcp_servers = ["codegraph"]
```

---

## 4. CLI Surface & Web Console

- `substrate init [--import-local]`: Bootstrap `~/.substrate/` and optionally import existing local harness configs into `env.toml` without modifying live files.
- `substrate plan`: Dry-run diff showing Class A symlink targets and Class B field-level diffs.
- `substrate apply`: Transactional snapshot + idempotent dual-track projection + SQLite audit record.
- `substrate status`: Live matrix of harnesses × managed resources × drift state + `magpie` supply summary.
- `substrate diff`: Show current filesystem drift against desired manifest.
- `substrate rollback [snapshot-id]`: Byte-for-byte restore of pre-apply snapshot.
- `substrate audit`: Detect skill conflicts, broken symlinks, `magpie library` ownership collisions, Codex hook `trusted_hash` mismatches, and estimated startup context token budget.
- `substrate daemon [--addr 127.0.0.1:4242]` / `substrate web`: Run background `inotify` drift guard + Axum API + embedded React Web Console.
- `substrate exec -- <command...>`: Launch command in an unprivileged `unshare -r -m` read-only bind-mount sandbox for Class A targets.

---

## 5. Objective Verification Suite

1. **Rogue Agent Adversarial Suite**: Automated tests executing `write`, `chmod +w && write`, `atomic rename`, `unlink + recreate`, and `symlink swap` against both Class A and Class B managed targets in an isolated `$HOME`, verifying block or `<50ms` auto-heal + SQLite audit logging.
2. **Real Harness Smoke Suite**: Launch real `claude`, `codex`, `omp`, `pi`, `agy` against a projected isolated `$HOME`, asserting `rc == 0` and intact runtime caches.
3. **Idempotency & Byte-Level Rollback**: Running `apply` twice performs `0` writes on the second pass; `rollback` restores exact pre-apply SHA-256 hashes; `config.toml` comments survive 100%.
4. **Magpie Zero-Oscillation Suite**: Run `magpie` mutations with the guard daemon active; verify `0` heal loops on non-owned fields and clean conflict detection + circuit breaking on overlapping fields.
