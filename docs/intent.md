# Plinth Human-Agent Console — Product & UI Design Intent (`intent.md`)

> **Usage**: This document is self-contained. Paste it into any AI chat or design critique session to get architectural improvements, visual craft upgrades, or high-craft interactive HTML prototypes for **Plinth's 2D Human-Agent Control Plane UI**.

---

## 1. What Plinth Is (Product Reality)

**Plinth** is a single-binary local control plane (Rust backend + embedded React/TS web console) for developers who run multiple AI coding harnesses on the same machine — such as **Claude Code**, **Codex CLI**, **Antigravity**, **OMP**, and **Pi**.

Instead of manually editing scattered `~/.claude.json`, `~/.codex/config.toml`, and skills folders (where tools drift, duplicate, bloat context tokens, or get broken by plugins/agents), Plinth compiles one declarative `~/.plinth/env.toml` **Manifest** into isolated per-harness configs, and runs a background **Drift Guard** + **Agent MCP Server**.

### Canonical Domain Vocabulary
- **Manifest** (`~/.plinth/env.toml`): Single declarative source of truth for capabilities, profiles, budgets, and agent policies.
- **Capability**: A managed **MCP Server** (e.g., `CodeGraph`, `Context7`, `Playwright`) or **Skill** workflow (e.g., `test-driven-development`), with status `active` / `disabled` / `leased` and optional flags `pinned` (always exposed in gateway hotbar) or `quarantined`/`sealed`/`locked`/`drifted`/`missing_env`.
- **Harness**: External AI coding client managed by Plinth. Tier-1 Official: `Claude Code`, `Codex CLI`; Tier-2 Community: `Antigravity`, `OMP`, `Pi`.
- **Profile**: Named workflow preset (e.g., `default`, `lean-daily`, `deep-research`) that switches active capabilities in one click.
- **Projection**: Deterministic compilation of the manifest into native config files on disk.
- **Drift & Circuit Breaker**: Out-of-band modification of a managed disk file; if external writes loop, a Circuit Breaker trips to prevent oscillation.
- **Snapshot**: Byte-exact immutable CAS backup created automatically before every `Apply`, enabling 1-second lossless rollback.
- **Budget**: Declared startup context ceiling (e.g., `12,000 tokens` and `100 tools`) to stop agent context bloat.
- **Session Lease (Mixed-Initiative)**: Time-bounded, non-persistent grant (e.g., `23m` TTL) letting an AI agent temporarily mount an MCP server (`postgres_mcp`) without mutating `env.toml` — human can **Promote** or **Revoke** in 1 click.
- **Proposal (Mixed-Initiative)**: Under `propose_only` policy, an AI agent submits a non-destructive change request (with token delta & target hosts) requiring human **Approve** or **Reject**.

---

## 2. The Core Design Problem (Dual-Audience Tension)

We are designing the **human-facing 2D Web Console** (`http://127.0.0.1:4242`). It must resolve a sharp tension:

1. **Novice-Friendly / Zero-Friction Onboarding ("一上来就能上手")**:
   - A first-time user should go from installing Plinth to safely managing their existing Claude/Codex configs in **< 30 seconds**.
   - **Fear of breaking local configs** is the #1 psychological blocker: novices must see *what files will change* before committing and feel an unmistakable **automatic Snapshot safety net**.
   - Zero memorization of TOML keys or jargon (`DIRECT`, `GATEWAY`, `rev-xxxx` must have plain-language affordances).
2. **Power-User Control & High-Craft Feel ("非常方便地操控，有创意、不粗糙")**:
   - Daily users manage **20 to 120+ capabilities** across multiple harnesses, switch profiles, triage drift/missing env vars, and review live Agent leases/proposals.
   - Needs **spatial muscle memory**, direct manipulation, keyboard accelerators (`⌘K`, `⌘J`, `/`), and instant cause-and-effect feedback (`< 50ms` WebSocket sync).

---

## 3. What Failed Before (Explicit Anti-Patterns to Reject)

Previous iterations failed for concrete reasons — **do NOT repeat these**:
- **Generic SaaS / CRUD Admin Table**: Plain dark boxes with harsh 1px grid borders, looking like a rough developer prototype rather than a crafted desktop-grade instrument.
- **Flattening 4 Orthogonal Dimensions into One Flat Pane**: Plinth naturally has 4 dimensions — *Scope (which harness)*, *Object (which capability/profile)*, *Inspect & Co-op (attributes, leases, proposals)*, and *Consequence & Time (disk Diff, live WS stream, Snapshot history)*. Cramming them into one list or hiding them behind disconnected top tabs destroys spatial flow.
- **3D / WebGL Gimmicks**: 3D starships/mechas hurt scannability and are permanently out of scope for the product binary.
- **Cockpit Suffocation**: Putting controls on all 4 edges *all expanded at once* at `1280×800`, squeezing the main canvas into a tiny claustrophobic slit.

---

## 4. Chosen Spatial Direction: Discord Frame + 4-Sided Control Surfaces + Bottom Partitioned Drawer

The operator specifically chose a **desktop-instrument spatial grammar**: **Discord's layered rail architecture as the base + bottom partitioned drawer + purposeful control surfaces on Top, Bottom, Left, and Right**.

### Strict Edge-to-Semantics Mapping (Zero Functional Duplication)

```text
┌────┬──────────────┬──────────────────────────────────────────┬────────────────┐
│ L1 │   TOP BAR    │ Breadcrumb · View Switch · Budget · ⌘K · Apply (🛡 Snap)   │
├────┼──────────────┼──────────────────────────────────────────┼────────────────┤
│HOST│ Profile Head │                                          │  RIGHT SURFACE │
│RAIL│ ──────────── │              CENTER STAGE                │  (Collapsible) │
│    │ ● Co-op/Alert│  - Empty: 3-step Import Scaffolding      │                │
│ALL │ ▼ MCP (8)    │  - Normal: Card Rack <-> Matrix Toggle   │ No selection:  │
│    │ ▼ Skills (6) │  - Direct-manipulation host cells        │ Active Leases  │
│CLD │ ▼ Rules/Hooks│  - Floating bulk-action bar on multi-sel │ Proposals      │
│CDX │ ▼ Warehouse  │                                          │ Host Health    │
│AGY │ ──────────── │                                          │                │
│OMP │ [GUARD POD]  │                                          │ Item selected: │
│    │ ● LIVE rev   │                                          │ Probe / Env /  │
│ +  │ ⏸  ⚡  ↩     │                                          │ Collapsible    │
│    │              │                                          │ env.toml       │
├────┴──────────────┴──────────────────────────────────────────┴────────────────┤
│ ═══ BOTTOM PARTITIONED DRAWER (34px docked bar default; draggable / ⌘J) ═════ │
│ [Bay A: Desired vs Live Diff] │ [Bay B: WS Event Stream & Quick Triage] │ [Bay C: Snapshot Timeline] │
└───────────────────────────────────────────────────────────────────────────────┘
```

1. **Left Surface (Dual Rail — Discord's Core DNA: "Who am I controlling?")**:
   - **Zone L1 · Far-Left Harness Rail (`60px`, deepest surface)**: `ALL` master hub + individual Harness icons (`Claude`, `Codex`, `AGY`, `OMP`, `Pi`) with Discord's signature left-edge white pill indicator (half-height on hover, full-height active) and **pulsing red badge** when a harness is `OutOfSync` or breaker-tripped. Bottom pinned `+` button to scan/add a harness.
   - **Zone L2 · Inner Navigation & Bottom Guard Pod (`224px`)**:
     - Top: **Profile Switcher Header** (like Discord Server Name dropdown) with token-delta previews.
     - Middle: Collapsible category tree (`Needs Attention / Co-op`, `MCP Servers`, `Skills`, `Rules & Hooks`, `Warehouse`).
     - **Bottom Fixed "Discord Voice Card" Reimagined -> Guard & Gateway Control Pod**: Always anchored at bottom-left showing `● LIVE · Drift Guard` + `rev-7b0310` + 3 tactile hardware-style toggle buttons: **Pause/Resume Guard**, **Toggle Gateway Hot-Swap**, **Emergency Rollback**.
2. **Top Surface (`48px` — Telemetry & Safe Commit)**:
   - Left: Scope breadcrumb (`ALL / Codex CLI · OutOfSync`) + Card/Matrix view switch.
   - Center: **Budget Heartbeat Gauge** (`2,946 / 12,000t · 64T`) with hover breakdown of top token consumers.
   - Right: `⌘K` Command Palette trigger + explicit `🛡 Auto-Snapshot` badge + primary `Apply` button (pulses and shows file count like `Apply · 2 files` whenever Desired != Live).
3. **Right Surface (`280–300px`, collapsible — Discord Member List × Context Inspector)**:
   - **When nothing is selected**: Acts like Discord's Online Members panel — shows **Live Agent Co-op Entities** (active `Session Leases` with live TTL countdowns + Promote/Revoke, pending `Proposals` with Approve/Reject, and Host Sync health).
   - **When a capability is selected**: Smoothly transitions into the **Capability Inspector** (per-host toggles, Pin to hotbar, missing env var callout, live health probe trigger, and progressively disclosed `env.toml` snippet).
4. **Bottom Surface — Partitioned Draggable Drawer (Verify, Stream & Time)**:
   - **Default Docked State (`34px` slim console bar)**: Never steals screen real estate by default; displays 3 live bay status pills (`Diff: 2 files` · `Stream: codex proposed playwright` · `Snapshot: #42 HEAD`).
   - **Expanded State (`220–320px`, resizable via drag handle or `⌘J`)**: Splits horizontally into **3 parallel bays** (each individually collapsible/maximizable):
     - **Bay A · Desired vs Live Diff**: Live unified diff of `~/.claude.json` / `~/.codex/config.toml` updated instantaneously whenever the user toggles a capability in the center stage.
     - **Bay B · Live WS Stream & Quick Triage**: Millisecond WebSocket stream (`agent_propose`, `agent_session_lease`, `drift_healed`, `apply`) with inline Approve / Promote / Reject actions.
     - **Bay C · Snapshot Time-Machine**: Compact timeline of immutable CAS snapshots (`#42 HEAD`, `#41`, `#40`) with 1-click diff compare and lossless restore.
5. **Center Stage (Adaptive Dual-Mode Canvas)**:
   - **Cold Start (`0` items)**: High-craft 3-step Empty-State Scaffolding (*1. Scan & import existing Claude/Codex configs -> 2. Pick a starter Profile -> 3. Preview Diff & apply safely*).
   - **Active Use**: Switchable between **Crafted Card Rack** (novice-friendly, readable descriptions + host pills + tactile switches) and **High-Density Projection Matrix** (power-user table with directly clickable `CLAUDE / CODEX / AGY / OMP` projection cells + multi-select bulk bar).

---

## 5. Non-Negotiable HCI & Craft Principles

1. **Default Calm, Expand on Intent**: At `1280×800`, bottom drawer starts docked (`34px`) and right panel starts collapsed unless widened (`>=1440px`) or triggered by selection/crisis — keeping `>= 70%` area for the center stage.
2. **3-Stop Surface Elevation (No Harsh Wireframe Borders)**: Use subtle tonal depth steps (like Discord/Raycast/Ableton: `#0B0D12` rail -> `#11141C` sidebar -> `#161A24` canvas -> `#1D2230` elevated cards/drawer) instead of high-contrast 1px boxes everywhere.
3. **Immediate Cause & Effect (Close Gulf of Execution & Evaluation)**: Toggling any capability immediately updates the Budget gauge, marks `Apply · N files`, and refreshes Bay A's Diff preview.
4. **Mixed-Initiative Respect**: Every mutation carries `expected_revision`; if an agent or CLI edits `env.toml` concurrently (`409 REVISION_CONFLICT`), show a clean non-destructive refresh/merge banner instead of overwriting.
5. **Zero-Jargon Novice Safety**: Every technical pill (`DIRECT`, `GATEWAY`, `LEASE`, `CIRCUIT BREAKER`) exposes a 1-sentence human explanation on hover/inline.

---

## 6. Real Data Sample & 5 Stress Scenarios

Any design or prototype must hold up across all **5 real scenarios** at **`1280×800` and `1440×900`**:
1. **`empty_bare`**: `0` capabilities, local `~/.claude.json` & `~/.codex/config.toml` detected ready to import.
2. **`healthy_daily`**: 8 MCPs (`CodeGraph` 450t/12T, `Context7` 350t/6T, `DeepWiki` 350t/6T, `Normify` 450t/12T, `project_memory` 450t/12T, `SearchCode` 350t/6T, `plinth` 450t/10T [LOCKED], `Playwright` 450t/12T [disabled]) + 6 Skills (`agent-reach`, `brainstorming`, `code-review`, `systematic-debugging`, `test-driven-development`, `verification-before-completion`).
3. **`bloat_40x80`**: 40 MCPs + 80 Skills (120 items), `14,820 / 12,000t (124% overloaded)`, `286T`.
4. **`drift_breaker_crisis`**: `codex` & `antigravity` drifted, Circuit Breaker tripped on `~/.codex/config.toml`, 1 `SEALED` capability, 1 `MISSING_ENV`, 1 `CORRUPTED`.
5. **`agent_coop_leases`**: `Gateway ON`, active `Session Lease` (`postgres_mcp`, `claude-code`, `23m40s` remaining, `+380t`), pending `Proposal` (`codex` requesting `equip playwright`, `+450t`, reason: `"Run visual regression check on PR #42"`).

---

## 7. Backend Contract Already Built (No Backend Redesign Needed)

- `GET /api/v1/workbench` -> `{ revision, active_profile, harnesses[], equipment[], sets[], weight, guard, gateway, leases[], proposals[] }`
- `GET /api/v1/plan` -> Desired vs Live target file diffs
- `POST /api/v1/equipment/{id}` (with `expected_revision`, returns `409 REVISION_CONFLICT` on stale revision)
- `POST /api/v1/sets/activate`, `POST /api/v1/apply`, `POST /api/v1/rollback`
- `POST /api/v1/proposals/{id}/approve|reject`, `POST /api/v1/leases/{id}/promote`, `DELETE /api/v1/leases/{id}`
- `POST /api/v1/guard/pause|resume|reset_breakers`, `POST /api/v1/gateway`
- `WS /ws/events` -> real-time stream (`< 20ms` local latency)

---

## 8. Request to Reviewing AI

Please review this intent and help elevate it from "good spec" to **truly distinctive, museum-grade product craft**:
1. **Critique the 4-sided Discord + bottom partitioned drawer layout**: Where could it still feel cluttered, generic, or confusing for a first-time user? What creative spatial or micro-interaction ideas would make it feel genuinely original and effortless?
2. **Propose a sharper visual design system**: Exact surface elevation tokens, typography hierarchy, tactile control metaphors (especially for the bottom-left Guard Pod, the 3-bay bottom drawer, and the Card Rack <-> Matrix transition), and subtle motion choreography.
3. **Output a concrete upgrade spec (or single-file interactive HTML prototype)** demonstrating all 5 scenarios (`empty_bare`, `healthy_daily`, `bloat_40x80`, `drift_breaker_crisis`, `agent_coop_leases`) with resizable bottom partitioned drawer, Discord-style harness rail micro-interactions, and `⌘K` Command Palette.
