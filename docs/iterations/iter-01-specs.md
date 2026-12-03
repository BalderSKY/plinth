# Iteration 1 Specs — Config Drift, MCP Schema Divergence & Secret Hygiene

**Sources (Real User Pain Points):**
- Reddit `r/ClaudeAI`, `r/mcp`, `r/MCPservers` & GitHub Issues (Claude Code / Codex CLI):
  - Silently ignored shadow configs (`~/.claude/mcp.json` vs `~/.claude.json`)
  - Plaintext API keys committed/leaked in `mcpServers` / `config.toml`
  - Unpinned `npx -y` / `uvx` / `@latest` supply-chain risk
  - Cross-client variable leak (`${CLAUDE_PLUGIN_ROOT}` crashing Codex MCP handshake)
  - Destructive full-file overwrites wiping `~/.claude.json` user history/projects
  - Schema divergence across Claude, Codex, Antigravity, omp (`headers` vs `http_headers`, `type`, `timeout`, `env_vars`)

## 20 Converged Specs

| ID | Spec | Module |
| :--- | :--- | :--- |
| `I1-01` | Detect silently ignored shadow configs (`~/.claude/mcp.json`) in `audit` | `substrate-adapters` |
| `I1-02` | Detect plaintext secrets (`sk-`, `ghp_`, `xoxb-`, `AIza`, `AKIA`, `sbp_`, `Bearer `) in manifest & live configs | `substrate-core`, `substrate-adapters` |
| `I1-03` | Support `${env:VAR}` interpolation in `env`, `headers`, and `url` | `substrate-core`, `substrate-adapters` |
| `I1-04` | Flag unpinned package runners (`npx -y`, `uvx`, `@latest`) in `audit` | `substrate-adapters` |
| `I1-05` | Detect foreign client interpolation vars (`${CLAUDE_PLUGIN_ROOT}` in non-Claude targets) | `substrate-adapters` |
| `I1-06` | Support `headers: BTreeMap<String, String>` on `McpServerSpec` (mapped to `headers` / Codex `http_headers`) | `substrate-core`, `substrate-adapters` |
| `I1-07` | Support explicit `transport` (`stdio` \| `http` \| `sse`) with smart inference | `substrate-core`, `substrate-adapters` |
| `I1-08` | Support per-server `enabled: bool` toggle (default `true`) without deleting config | `substrate-core`, `substrate-adapters` |
| `I1-09` | Support per-server `timeout_secs: Option<u64>` mapped per harness | `substrate-core`, `substrate-adapters` |
| `I1-10` | Support per-server `cwd: Option<String>` for stdio MCP servers | `substrate-core`, `substrate-adapters` |
| `I1-11` | Auto-promote `${env:VAR}` in Codex MCP `env` to native Codex `env_vars` pass-through (zero plaintext on disk) | `substrate-adapters` |
| `I1-12` | Strict `EnvManifest::validate()` pre-flight check (command XOR url, valid hook JSON, secret & var checks) | `substrate-core` |
| `I1-13` | Add `substrate validate` CLI command and `GET /api/validate` HTTP endpoint | `substrate-cli`, `substrate-server` |
| `I1-14` | Refuse destructive overwrite of corrupted Class B JSON/TOML files (protect user history/projects) | `substrate-adapters` |
| `I1-15` | Expand `init --import-local` to all 5 harnesses (Claude, Codex, Antigravity, omp, Pi) with server deduplication | `substrate-adapters` |
| `I1-16` | Sanitize detected plaintext secrets into `${env:KEY}` placeholders during `init --import-local` | `substrate-adapters` |
| `I1-17` | Audit backup clutter (`.bak*` count) and malformed JSON/TOML across all 5 harness config dirs | `substrate-adapters` |
| `I1-18` | Add `diff_preview` to `PlanItem` listing added/removed/changed keys | `substrate-core`, `substrate-adapters` |
| `I1-19` | Enforce restrictive `0600` permissions when writing Class B files containing resolved headers/env secrets | `substrate-adapters` |
| `I1-20` | Automated integration test suite covering all 20 Iteration 1 specs | `substrate-cli/tests` |
