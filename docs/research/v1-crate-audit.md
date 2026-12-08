# Rust Workspace Crate Dependency & Cross-Crate Leakage Audit (v1.0)

> **Research Ticket**: [#5](https://github.com/BalderSKY/plinth/issues/5) (Part of Map [#1](https://github.com/BalderSKY/plinth/issues/1))  
> **Primary Sources**: Root `Cargo.toml`, all 5 workspace crate manifests and `src/*.rs` modules, `crates/plinth-cli/tests/*.rs`, and `web/src/api/client.ts`.

---

## 1. Workspace Topology & Dependency Graph

The workspace (`Cargo.toml:1-9`) contains **5 crates** totaling **21,162 LOC** (**16,133** production `src/*.rs` LOC + **5,029** integration test LOC in `crates/plinth-cli/tests/*.rs`):

```mermaid
flowchart TD
    cli["plinth-cli (bin, 2,789 src LOC + 5,029 test LOC)"]
    server["plinth-server (lib, 4,466 LOC)"]
    guard["plinth-guard (lib, 503 LOC)"]
    adapters["plinth-adapters (lib, 6,503 LOC)"]
    core["plinth-core (lib, 1,814 LOC)"]

    cli --> server
    cli --> guard
    cli --> adapters
    cli --> core
    server --> guard
    server --> adapters
    server --> core
    guard --> adapters
    guard --> core
    adapters --> core
```

### Internal & External Dependencies per Crate

| Crate | Manifest | Internal Workspace Deps | Key External Deps | Notable Observations |
| :--- | :--- | :--- | :--- | :--- |
| `plinth-core` | `crates/plinth-core/Cargo.toml:1-16` | _(none)_ | `anyhow`, `thiserror`, `serde`, `serde_json`, `toml`, `sha2`, `hex`, `chrono`, `rusqlite` (`bundled`), `uuid` | Couples pure domain/manifest types to `rusqlite` (SQLite persistence in `state.rs`). |
| `plinth-adapters` | `crates/plinth-adapters/Cargo.toml:1-16` | `plinth-core` | `anyhow`, `serde`, `serde_json`, `toml`, `toml_edit`, `sha2`, `hex`, `chrono`, `uuid` | No HTTP/git library; shells out to `curl` and `git` via `std::process::Command` (`market.rs:1622,1713,1736`). |
| `plinth-guard` | `crates/plinth-guard/Cargo.toml:1-14` | `plinth-core`, `plinth-adapters` | `anyhow`, `notify`, `tokio` (`full`), `serde`, `chrono`, `tracing` | Only uses `tokio::sync::broadcast`, yet inherits `tokio = { features = ["full"] }` (`Cargo.toml:28`). |
| `plinth-server` | `crates/plinth-server/Cargo.toml:1-19` | `plinth-core`, `plinth-adapters`, `plinth-guard` | `anyhow`, `axum` (`ws`), `tokio`, `tower-http` (`cors`), `rust-embed`, `mime_guess`, `serde`, `serde_json`, `toml`, `tracing` | Embeds `../../web/dist` at compile time (`lib.rs:28-30`); lacks `chrono`, so re-implements RFC3339 date formatting manually (`lib.rs:185-213`). |
| `plinth-cli` | `crates/plinth-cli/Cargo.toml:1-28` | `plinth-core`, `plinth-adapters`, `plinth-guard`, `plinth-server` | `anyhow`, `clap`, `tokio`, `serde_json`, `toml`, `tracing`, `tracing-subscriber`; dev: `axum`, `tempfile`, `sha2`, `hex`, `toml` | Binary-only crate (`[[bin]]` at `Cargo.toml:6-8`, no `lib.rs`); owns all 17 integration test suites (`crates/plinth-cli/tests/*.rs`). |

---

## 2. Module Inventory & Line Counts

### Production Modules (`16,133` LOC across 25 files)

| Crate | File | LOC | Primary Responsibility |
| :--- | :--- | ---: | :--- |
| **`plinth-core`** | `src/lib.rs` | 24 | Public re-exports |
| _(1,814 LOC)_ | `src/manifest.rs` | 841 | `EnvManifest` schema, profiles, validation, `${env:VAR}` & plaintext secret detection |
| | `src/state.rs` | 569 | SQLite `StateDb` (snapshots, managed resources, audit events, leases, agent proposals) |
| | `src/store.rs` | 156 | Content-addressed blob store (`CasStore`) |
| | `src/model.rs` | 150 | Core report & projection DTOs (`ProjectedTarget`, `PlanReport`, `StatusReport`, `AuditReport`) |
| | `src/workspace.rs` | 74 | `.plinth.toml` workspace overlay discovery & merging |
| **`plinth-adapters`** | `src/lib.rs` | 40 | Public re-exports |
| _(6,503 LOC)_ | `src/market.rs` | 2,795 | Built-in catalog, official MCP registry parser, HTTP/Git/LocalDir ingestion, supply-chain policy, install/blueprint transactions |
| | `src/engine.rs` | 782 | `ProjectionEngine` (plan, apply, rollback, snapshot diff, GC, status, Claude backup salvage) |
| | `src/harnesses.rs` | 768 | Per-harness compilation (`compile_targets`), local config import (`import_local_manifest`), full environment audit (`run_audit`) |
| | `src/hooks.rs` | 412 | Hook guardrail stdin evaluator, PreToolUse snippet generator, static hook linter |
| | `src/mcp_health.rs` | 376 | Executable resolution & live JSON-RPC MCP server probing |
| | `src/bundle.rs` | 304 | Portable bundle export/import, lockfile generation/verification, `.env.template` & `CODEOWNERS` rendering |
| | `src/skills.rs` | 298 | Skill frontmatter/token scanner, duplicate & Jaccard overlap detector, prompt-injection security scanner |
| | `src/doctor.rs` | 296 | Self-diagnostics, daemon PID file lifecycle, systemd unit & shell-hook generators |
| | `src/patcher.rs` | 224 | Canonical hashing & CST/field-level JSON/TOML patchers |
| | `src/workspace.rs` | 115 | Project-scoped `.mcp.json`, `AGENTS.md`, `CLAUDE.md` compilation |
| | `src/magpie.rs` | 93 | Magpie library overlap inspection |
| **`plinth-guard`** | `src/lib.rs` | 5 | Public re-exports |
| _(503 LOC)_ | `src/watcher.rs` | 460 | `notify` file watcher, `GuardHandle`, maintenance pause, oscillation circuit breaker, auto-heal |
| | `src/sandbox.rs` | 38 | Unprivileged `unshare -r -m` read-only bind-mount runner |
| **`plinth-server`** | `src/v1.rs` | 2,439 | `/api/v1/*` contract DTOs, `WorkbenchState`/`DiagnosticsState` builders, 17 v1 HTTP handlers, optimistic-lock & manifest mutation logic |
| _(4,466 LOC)_ | `src/lib.rs` | 1,195 | `AppState`, `build_router`, `run_server`, 36 legacy `/api/*` route handlers, `/ws/events`, `rust-embed` static UI |
| | `src/loadout.rs` | 832 | Armory/loadout domain model (`LoadoutView`), seal detection/unsealing, weight/token budget classification, harness slot rollup |
| **`plinth-cli`** | `src/mcp_server.rs` | 1,369 | Stdio JSON-RPC 2.0 MCP server (`run_mcp_stdio_server`), 14 `plinth_*` tool definitions & dispatch, manifest mutation & proposal/lease handling |
| _(2,789 LOC)_ | `src/main.rs` | 850 | `clap` CLI definition & command dispatch |
| | `src/gateway.rs` | 570 | `GatewayRuntime`, `DownstreamClient` (stdio + `curl` HTTP proxy), `SessionLease`, hotbar tool aggregation |

### Test Suite Inventory (`5,029` LOC across 17 files, all in `crates/plinth-cli/tests/`)

`iter01_config_mcp_secrets.rs` (173), `iter02_skills_context_bloat.rs` (116), `iter03_hooks_guardrails.rs` (124), `iter04_workspaces_profiles.rs` (148), `iter05_mcp_diagnostics.rs` (115), `iter06_portability_bundles.rs` (92), `iter07_snapshots_recovery.rs` (119), `iter08_guard_resilience.rs` (115), `iter09_web_api_ux.rs` (108), `iter10_doctor_service_dx.rs` (64), `iter11_agent_mcp_server.rs` (307), `iter12_armory_loadout.rs` (636), `iter13_market_warehouse.rs` (754), `iter14_gateway_generations_registry.rs` (837), `iter15_api_v1_contract.rs` (813), `iter16_v1_contract_coop.rs` (217), `verification_suite.rs` (349).

---

## 3. Cross-Crate Placement Issues & Architectural Leakage

### 3.1 Runtime Services Trapped Inside Binary-Only `plinth-cli`

- **`crates/plinth-cli/src/mcp_server.rs` (1,369 LOC)** and **`crates/plinth-cli/src/gateway.rs` (570 LOC)** account for **69.5%** of `plinth-cli` (`1,939 / 2,789` LOC).
- `gateway.rs` implements `GatewayRuntime` (`gateway.rs:201`), `DownstreamClient` (`gateway.rs:20`, spawning stdio MCP servers at `gateway.rs:38` and proxying HTTP MCP servers via `Command::new("curl")` at `gateway.rs:541`), and ephemeral `SessionLease` tracking (`gateway.rs:12`).
- `mcp_server.rs` implements the full MCP JSON-RPC 2.0 server (`run_mcp_stdio_server` at `mcp_server.rs:14`, `handle_jsonrpc_message` at `mcp_server.rs:56`) dispatching **14 tools** (`plinth_status`, `plinth_mcp_list`, `plinth_mcp_probe`, `plinth_skills_list`, `plinth_profile_list`, `plinth_plan`, `plinth_tool_search`, `plinth_tool_invoke`, `plinth_equip_mcp`, `plinth_switch_profile`, `plinth_toggle_skill`, `plinth_rollback`, `plinth_market_search`, `plinth_market_install` at `mcp_server.rs:529-1152`).
- **Leakage impact**: Because `plinth-cli` has no library target (`crates/plinth-cli/Cargo.toml:6-8`), `plinth-server` cannot share `GatewayRuntime` or reuse tool/mutation handlers in-process, and integration tests (`iter11_agent_mcp_server.rs:7-28`, `iter14_gateway_generations_registry.rs:21-23`) are forced to spawn `CARGO_BIN_EXE_plinth`.

### 3.2 Domain & Application Logic Inside HTTP Transport Crate `plinth-server`

- **`crates/plinth-server/src/loadout.rs` (832 LOC)** contains **zero Axum/HTTP code** (imports only `anyhow`, `serde`, `std`, `plinth_adapters`, `plinth_core` at `loadout.rs:1-12`). It owns core domain rules:
  - Seal detection and unsealing (`detect_seal_detail` at `loadout.rs:155`, `unseal_mcp_spec` at `loadout.rs:183`)
  - Token/tool cost estimation and weight tiering (`estimate_weapon_cost` at `loadout.rs:235`, `compute_rules_tokens` at `loadout.rs:267`, `classify_weight_tier` at `loadout.rs:276`)
  - Harness slot rollup (`build_harnesses` at `loadout.rs:402`) and full `build_loadout_view` (`loadout.rs:693`).
- **`crates/plinth-server/src/v1.rs` (2,439 LOC)** mixes three layers in one file:
  1. HTTP wire DTOs (`v1.rs:34-432`)
  2. Read-model domain aggregation (`build_workbench_state` at `v1.rs:776`, `build_diagnostics_state` at `v1.rs:1151`, `compute_manifest_revision` at `v1.rs:1243`)
  3. Axum handlers + manifest/skill/lease/proposal write transactions (`v1.rs:1361-2439`).
- **`crates/plinth-server/src/lib.rs` (1,195 LOC)** re-implements RFC3339 date math manually (`unix_secs_to_rfc3339` at `lib.rs:185-213`) because `chrono` is not in `plinth-server/Cargo.toml`, and keeps 36 legacy `/api/*` handlers alongside `/api/v1/*`.

### 3.3 `plinth-adapters` as an Overloaded Kitchen Sink (6,503 LOC)

- **`crates/plinth-adapters/src/market.rs` (2,795 LOC — 43% of the crate)** combines 6 distinct concerns:
  1. Hardcoded curated catalog & blueprints (`market.rs:199-500`, `752-811`)
  2. Supply-chain pinning policy (`assess_supply_chain` at `market.rs:634`, `enforce_supply_chain_policy` at `market.rs:725`)
  3. Official MCP registry & custom catalog JSON parsers (`market.rs:869-1387`)
  4. External I/O via `Command::new("curl")` (`market.rs:1622`) and `Command::new("git")` (`market.rs:1713,1736`)
  5. Local warehouse scanning (`market.rs:1430-1582`)
  6. Manifest + skill installation transactions (`prepare_market_install` / `execute_prepared_market_install` / `prepare_blueprint_apply` / `execute_prepared_blueprint_apply` at `market.rs:2461-2795`).
- **`crates/plinth-adapters/src/harnesses.rs` (768 LOC)** combines target compilation (`compile_targets` at `harnesses.rs:140`), local config import (`import_local_manifest` at `harnesses.rs:384`), and **orchestrating the entire multi-subsystem audit** (`run_audit` at `harnesses.rs:505-768`, which pulls in `hooks`, `magpie`, `mcp_health`, `skills`, and `manifest.validate()`).
- **`crates/plinth-adapters/src/engine.rs` (782 LOC)** embeds Claude-only backup recovery (`salvage_candidates` / `salvage_claude_json` at `engine.rs:673-718`) directly on the generic `ProjectionEngine`.
- **`crates/plinth-adapters/src/doctor.rs` (296 LOC)** mixes daemon PID-file management (`DaemonPidFile`, `clean_stale_pid_file`, `is_pid_live_plinth`), environment diagnostics (`run_doctor`), and systemd/shell-hook template rendering (`render_systemd_user_unit`, `render_shell_hook`).

### 3.4 Minor Leakage in `plinth-core` & `plinth-guard`

- **`plinth-core`**: `manifest.rs` embeds default harness lists (`manifest.rs:144-151`, `160-162`) and a Claude-specific `${CLAUDE_PLUGIN_ROOT}` lint rule (`manifest.rs:743-758`). `state.rs` brings `rusqlite` into the foundational crate.
- **`plinth-guard`**: Generally clean and harness-agnostic, but `watcher.rs:198` implicitly derives the manifest path as `engine.store.root().parent().map(|d| d.join("env.toml"))` instead of receiving `manifest_path` explicitly.

### 3.5 Concrete Cross-Crate Code Duplication

| Duplicated Helper / Logic | Locations |
| :--- | :--- |
| Blocking manifest validation | `crates/plinth-adapters/src/market.rs:2356` (`validate_blocking_issues`), `crates/plinth-server/src/v1.rs:1372` (`validate_blocking_manifest`), `crates/plinth-cli/src/mcp_server.rs:426` (`validate_blocking_manifest`) |
| Active-profile MCP insertion | `crates/plinth-adapters/src/market.rs:2310`, `crates/plinth-server/src/v1.rs:1389` (`ensure_mcp_in_active_profile`) |
| Skill enable/disable manifest mutation | `crates/plinth-adapters/src/market.rs:2324`, `crates/plinth-server/src/v1.rs:1403` (`set_skill_enabled_in_manifest`) |
| Atomic file writes | `crates/plinth-adapters/src/market.rs:1540` (`write_atomic`), `crates/plinth-server/src/v1.rs:1361` (`write_toml_atomic`) |
| `~/` home expansion | `crates/plinth-adapters/src/harnesses.rs:474`, `crates/plinth-adapters/src/skills.rs:47` (`expand_home`) |
| Default 4-harness list `["claude","codex","antigravity","omp"]` | `crates/plinth-core/src/manifest.rs:144-151`, `crates/plinth-adapters/src/harnesses.rs:150-155`, `crates/plinth-adapters/src/market.rs:501`, `crates/plinth-server/src/v1.rs:1047` |
| Canonical 5-harness list `["claude","codex","antigravity","pi","omp"]` | `crates/plinth-adapters/src/harnesses.rs:711`, `crates/plinth-server/src/loadout.rs:403` |

---

## 4. Legacy `/api/*` Route Inventory & Test / Frontend Coupling

### Frontend Coupling (`web/src/api/client.ts:178-262`)

- The React Web UI calls **exclusively `/api/v1/*`** (16 v1 endpoints). It has **zero references** to any legacy `/api/*` route.

### Complete Legacy `/api/*` Route Table (`crates/plinth-server/src/lib.rs:261-296`)

`build_router` registers **17 `/api/v1/*` routes** (`lib.rs:232-260`), **36 legacy `/api/*` route lines** (**37 method-route endpoints** counting `GET`+`PUT /api/manifest/toml`, `lib.rs:261-296`), and **`/ws/events`** (`lib.rs:297`).

Only **4** integration test files (`iter09_web_api_ux.rs`, `iter12_armory_loadout.rs`, `iter13_market_warehouse.rs`, `iter14_gateway_generations_registry.rs`) still call legacy routes, covering **13 of 37** legacy endpoints. The remaining **24 legacy endpoints have zero callers** in either `web/src/` or `crates/*/tests/`.

| # | Method & Path | Registration (`lib.rs`) | Handler (`lib.rs`) | Test Callers (`crates/plinth-cli/tests/*.rs`) |
| :-: | :--- | :---: | :---: | :--- |
| 1 | `GET /api/loadout` | `:261` | `:333` | `iter12_armory_loadout.rs:322,398,466,607` |
| 2 | `POST /api/loadout/unseal/{name}` | `:262` | `:399` | `iter12_armory_loadout.rs:390,439` |
| 3 | `POST /api/loadout/skill` | `:263` | `:442` | `iter12_armory_loadout.rs:485,508` |
| 4 | `POST /api/gateway/config` | `:264` | `:341` | `iter14_gateway_generations_registry.rs:261,798,821` |
| 5 | `GET /api/market` | `:265` | `:525` | `iter13_market_warehouse.rs:213,249,256,566,581`; `iter14_gateway_generations_registry.rs:551` |
| 6 | `POST /api/market/sources` | `:266` | `:570` | `iter13_market_warehouse.rs:229,535,602`; `iter14_gateway_generations_registry.rs:521,537` |
| 7 | `DELETE /api/market/sources/{id}` | `:267` | `:622` | `iter13_market_warehouse.rs:326,333` |
| 8 | `POST /api/market/install` | `:268` | `:724` | `iter13_market_warehouse.rs:266,282,298,311`; `iter14_gateway_generations_registry.rs:598,612,623` |
| 9 | `POST /api/market/blueprint` | `:269` | `:771` | `iter13_market_warehouse.rs:357,407` |
| 10 | `GET /api/status` | `:270` | `:799` | _(none)_ |
| 11 | `GET /api/plan` | `:271` | `:807` | _(none)_ |
| 12 | `GET /api/validate` | `:272` | `:815` | _(none)_ |
| 13 | `GET /api/doctor` | `:273` | `:820` | _(none)_ |
| 14 | `GET /api/audit` | `:274` | `:829` | _(none)_ |
| 15 | `GET /api/skills` | `:275` | `:834` | _(none)_ |
| 16 | `GET /api/hooks` | `:276` | `:839` | _(none)_ |
| 17 | `GET /api/mcp/health` | `:277` | `:844` | _(none)_ |
| 18 | `POST /api/mcp/{name}/toggle` | `:278` | `:849` | `iter09_web_api_ux.rs:80` |
| 19 | `GET /api/magpie` | `:279` | `:922` | _(none)_ |
| 20 | `GET /api/events` | `:280` | `:926` | _(none)_ |
| 21 | `GET /api/snapshots` | `:281` | `:933` | _(none)_ |
| 22 | `POST /api/snapshots/create` | `:282` | `:940` | _(none)_ |
| 23 | `GET /api/snapshots/{id}/diff` | `:283` | `:948` | _(none)_ |
| 24 | `POST /api/gc` | `:284` | `:958` | _(none)_ |
| 25 | `GET /api/manifest` | `:285` | `:967` | _(none)_ |
| 26 | `GET /api/manifest/toml` | `:286` | `:885` | `iter09_web_api_ux.rs:85` |
| 27 | `PUT /api/manifest/toml` | `:286` | `:893` | `iter09_web_api_ux.rs:89` |
| 28 | `GET /api/profiles` | `:287` | `:972` | _(none)_ |
| 29 | `GET /api/bundle/export` | `:288` | `:993` | _(none)_ |
| 30 | `GET /api/bundle/lock` | `:289` | `:998` | _(none)_ |
| 31 | `POST /api/apply` | `:290` | `:1003` | _(none)_ |
| 32 | `POST /api/rollback` | `:291` | `:1017` | `iter13_market_warehouse.rs:448`; `iter14_gateway_generations_registry.rs:270` |
| 33 | `POST /api/profile` | `:292` | `:1039` | _(none)_ |
| 34 | `GET /api/guard/status` | `:293` | `:1070` | _(none)_ |
| 35 | `POST /api/guard/pause` | `:294` | `:1074` | `iter09_web_api_ux.rs:93` |
| 36 | `POST /api/guard/resume` | `:295` | `:1083` | `iter09_web_api_ux.rs:97` |
| 37 | `POST /api/guard/reset-breakers` | `:296` | `:1088` | _(none)_ |

> **Non-legacy note**: `/ws/events` (`lib.rs:297`) is actively tested by `iter12_armory_loadout.rs:550`, and `iter15_api_v1_contract.rs` + `iter16_v1_contract_coop.rs` exclusively test `/api/v1/*`. `iter10_doctor_service_dx.rs:8` only imports `plinth_server::bind_with_fallback`.

---

## 5. Hardcoded Per-Harness Branching Hotspots

Adding a new harness (e.g., Cursor, Windsurf, OpenCode) currently requires editing **at least 10 files across 4 crates** because there is no `HarnessAdapter` trait or harness registry:

| Crate & File | Line(s) | Hardcoded Harness Logic |
| :--- | :--- | :--- |
| **`plinth-adapters/src/harnesses.rs`** | `:31-42`, `:62-66`, `:72-76`, `:87-118` | `build_mcp_json_for_harness`: branches on `"claude"` (`type` field) and `"codex"` (`http_headers`, `startup_timeout_sec`, `env_vars` promotion, `enabled_tools`/`disabled_tools`). |
| **`plinth-adapters/src/harnesses.rs`** | `:150-155`, `:193-307` | `compile_targets`: sequential per-harness blocks for `claude` (`~/.claude.json`), `codex` (`~/.codex/config.toml` + `AGENTS.md`), `antigravity` (`~/.gemini/config/mcp_config.json`), `omp` (`~/.omp/agent/mcp.json` + `AGENTS.md`). |
| **`plinth-adapters/src/harnesses.rs`** | `:387-469` | `import_local_manifest`: hardcoded file paths for `claude`, `antigravity`, `omp`, `codex` MCPs, Codex `AGENTS.md`, and 3 hook files. |
| **`plinth-adapters/src/harnesses.rs`** | `:521-530`, `:548-600`, `:711` | `run_audit`: Claude shadow config (`~/.claude/mcp.json`), 6-file malformed-config list (adds `pi`), 3-dir backup clutter scan, 5-harness budget loop `["claude","codex","antigravity","pi","omp"]`. |
| **`plinth-adapters/src/hooks.rs`** | `:37-38`, `:239-301`, `:372` | Hardcoded protected hook paths (`.claude/settings.json`, `.codex/hooks.json`), Claude `hasTrustDialogHooksAccepted` check, Codex `trusted_hash` sync check, Codex `$TOOL_INPUT` lint. |
| **`plinth-adapters/src/engine.rs`** | `:673-718` | `salvage_candidates` / `salvage_claude_json`: hardcoded `~/.claude/backups` and `~/.claude.json`. |
| **`plinth-adapters/src/skills.rs`** | `:221-227` | Duplicate skill scan hardcodes `.claude/skills`, `.codex/skills`, `.gemini/config/skills`, `.omp/agent/skills`. |
| **`plinth-adapters/src/workspace.rs`** | `:20-27`, `:72-115` | `export_claude_mcp_json` filters `h == "claude" \|\| h == "*"`; `project_workspace_files` hardcodes `.mcp.json`, `AGENTS.md`, `CLAUDE.md`. |
| **`plinth-adapters/src/doctor.rs`** | `:207`, `:285-290` | Binary check loop `["claude","codex","agy","pi","omp","magpie"]`; shell hook wraps `claude()`. |
| **`plinth-adapters/src/bundle.rs`** | `:300-301` | `render_codeowners` hardcodes `.claude/` and `.codex/`. |
| **`plinth-core/src/manifest.rs`** | `:144-151`, `:160-162`, `:743-758` | Default MCP/rule harness lists; `${CLAUDE_PLUGIN_ROOT}` foreign-var leak check when `h != "claude"`. |
| **`plinth-server/src/loadout.rs`** | `:394-403` | `is_mcp_target_path` checks `.claude.json` / `.codex/config.toml` / `mcp_config.json` / `mcp.json`; `build_harnesses` hardcodes `["claude","codex","antigravity","pi","omp"]`. |
| **`plinth-server/src/v1.rs`** | `:1047` | Fallback harness list `["claude","codex","antigravity","omp"]`. |
| **`plinth-guard`** | _(none)_ | **0 hardcoded harness branches.** `watcher.rs` and `sandbox.rs` operate entirely on `ProjectedTarget` / `&[PathBuf]`. |

---

## 6. Key Implications for v1.0 Crate-Boundary Redesign

1. **Extract `mcp_server.rs` + `gateway.rs` out of `plinth-cli`** into a dedicated library crate (e.g., `plinth-gateway` / `plinth-mcp`) so `plinth-cli` becomes a thin binary entrypoint (`main.rs`) and `plinth-server` + tests can consume gateway/MCP logic directly in-process.
2. **Pull domain/application services out of `plinth-server`** (`loadout.rs`, `v1.rs` workbench/diagnostics builders, and manifest-mutation commands) into an application/control-plane layer, leaving `plinth-server` purely responsible for Axum routing, HTTP/WS transport, auth, and static UI serving.
3. **Split `plinth-adapters`** along clean seams: a trait-based harness registry (`HarnessAdapter`) to collapse the 10-file per-harness branching hotspots, separate from catalog/market ingestion (`market.rs`, 2,795 LOC) and projection/audit orchestration (`engine.rs`, `doctor.rs`, `bundle.rs`).
4. **Retire legacy `/api/*` routes cleanly**: 24 of 37 legacy endpoints can be deleted immediately with zero test impact; the remaining 13 endpoints only require migrating 4 test files (`iter09`, `iter12`, `iter13`, `iter14`) onto `/api/v1/*` (which `web/src/` already uses exclusively).
5. **Deduplicate shared mutation/validation primitives** (`validate_blocking_manifest`, `ensure_mcp_in_active_profile`, `set_skill_enabled_in_manifest`, atomic writes, `expand_home`) into a single owner before refactoring callers.
