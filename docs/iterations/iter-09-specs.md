# Iteration 9 Specs — Web Console Power-User UX & Interactive Control API

**Sources (Real User Pain Points):**
- GitHub Issues (`cc-switch`, `cc-switch-ui`, `mcphub`, MCP web dashboards):
  - Blank `null` flashes on load instead of structured loading states
  - Disruptive `window.confirm()` native dialogs and missing unified toast feedback
  - Lack of 1-click MCP enable/disable toggles and live health/latency badges in the UI
  - No live maintenance pause/resume/circuit-breaker controls in the web header
  - No built-in manifest editor with pre-flight validation or snapshot diff inspector
  - Admin token instability on restarts when running headless web consoles

## 20 Converged Specs

| ID | Spec | Module |
| :--- | :--- | :--- |
| `I9-01` | Add `POST /api/mcp/{name}/toggle` endpoint to enable/disable an MCP server, persist `env.toml`, reload guard, and apply | `substrate-server` |
| `I9-02` | Add `GET /api/manifest/toml` returning raw TOML string of `env.toml` | `substrate-server` |
| `I9-03` | Add `PUT /api/manifest/toml` parsing & validating TOML via `EnvManifest::validate()` before saving (rejecting invalid TOML with HTTP 400) | `substrate-server` |
| `I9-04` | Support optional persistent `SUBSTRATE_WEB_TOKEN` auth guard (`X-Substrate-Token` or `Authorization: Bearer`) on mutating API routes without cycling across restarts | `substrate-server` |
| `I9-05` | Multi-tab Web Console navigation (`Overview`, `MCP Servers`, `Skills & Budget`, `Hooks & Audit`, `Snapshots & GC`, `Manifest Editor`) | `web/src/App.jsx` |
| `I9-06` | Structured loading skeleton state eliminating blank `null` flash on initial fetch | `web/src/App.jsx` |
| `I9-07` | Custom in-app confirmation banner replacing native `window.confirm()` for Rollback & GC | `web/src/App.jsx` |
| `I9-08` | Topbar live Drift Guard controls: `Pause 5m` / `Resume` button + live `PAUSED` / `BREAKER TRIPPED` badge + 1-click `Reset Breakers` | `web/src/App.jsx` |
| `I9-09` | MCP Servers tab: 1-click Enable/Disable toggle button per server with immediate status refresh | `web/src/App.jsx` |
| `I9-10` | MCP Servers tab: live health badges (`Healthy`/`Degraded`/`Unhealthy`/`Disabled`), resolved binary path, missing env vars, and issues list | `web/src/App.jsx` |
| `I9-11` | Skills & Budget tab: live search box + filter pills (`All`, `Warnings/Bloat`, `Security Flags`) | `web/src/App.jsx` |
| `I9-12` | Skills & Budget tab: display duplicate skill locations and Jaccard description overlap alerts | `web/src/App.jsx` |
| `I9-13` | Hooks & Audit tab: display all `audit` findings with severity filter (`All`, `Error`, `Warn`, `Info`) | `web/src/App.jsx` |
| `I9-14` | Snapshots & GC tab: list snapshots with 1-click `Create Verified Snapshot`, `Inspect Diff`, `Rollback`, and `Run GC` | `web/src/App.jsx` |
| `I9-15` | Manifest Editor tab: monospace TOML editor with `Validate` and `Save & Reload` actions + inline error display | `web/src/App.jsx` |
| `I9-16` | Portable Bundle 1-click download (`Export Redacted Bundle` triggering `/api/bundle/export`) | `web/src/App.jsx` |
| `I9-17` | Automatic WebSocket reconnection with backoff on daemon restart | `web/src/App.jsx` |
| `I9-18` | Responsive layout & accessible ARIA labels on controls/tabs | `web/src/styles.css`, `web/src/App.jsx` |
| `I9-19` | Expose `build_router(state)` publicly from `substrate-server` for zero-port-conflict integration testing | `substrate-server` |
| `I9-20` | Automated integration test suite covering HTTP API endpoints (toggle MCP, manifest TOML validation/save, guard pause/resume, snapshots, auth token) | `substrate-cli/tests` |
