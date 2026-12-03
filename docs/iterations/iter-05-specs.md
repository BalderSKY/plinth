# Iteration 5 Specs — MCP Healthchecks, Stdout-Pollution Guard & Diagnostics

**Sources (Real User Pain Points):**
- GitHub Issues & Reddit (`r/ClaudeCode`, `r/mcp`):
  - `spawn npx ENOENT` / `nvm` & `fnm` `PATH` desync when GUI apps launch MCP servers without shell PATH
  - `stdout` pollution (stray `console.log`/`print` banners) breaking JSON-RPC 2.0 framing silently
  - Missing `${env:VAR}` at runtime causing immediate silent exit code 1
  - Relative `cwd` / non-existent working directory failures
  - Slow/hanging `npx -y` startups timing out handshakes and leaving zombie processes

## 20 Converged Specs

| ID | Spec | Module |
| :--- | :--- | :--- |
| `I5-01` | Resolve MCP `command` executable via absolute path or `$PATH` lookup (`resolve_executable`) | `substrate-adapters/mcp_health` |
| `I5-02` | Verify resolved binary exists and has executable permission bit (`0o111`) | `substrate-adapters/mcp_health` |
| `I5-03` | Warn when stdio server uses bare relative `npx`/`node`/`uv`/`uvx` instead of pinned absolute path (GUI/nvm PATH desync risk) | `substrate-adapters/mcp_health` |
| `I5-04` | Detect `nvm`/`fnm` versioned paths in resolved binary and note stability recommendation | `substrate-adapters/mcp_health` |
| `I5-05` | Verify `cwd` (when configured) exists and is a directory | `substrate-adapters/mcp_health` |
| `I5-06` | Audit all `${env:VAR}` references in `env`, `headers`, `url`, and `env_vars` against live environment and list missing vars | `substrate-adapters/mcp_health` |
| `I5-07` | Validate remote `url` scheme (`http://` or `https://`) and non-empty host | `substrate-adapters/mcp_health` |
| `I5-08` | Optional TCP reachability probe (`host:port`) with bounded timeout for remote HTTP/SSE MCP servers | `substrate-adapters/mcp_health` |
| `I5-09` | Live stdio JSON-RPC 2.0 `initialize` handshake probe sending real MCP `initialize` request over `stdin` | `substrate-adapters/mcp_health` |
| `I5-10` | Detect `stdout` pollution: flag any non-JSON lines emitted to `stdout` before/around JSON-RPC response | `substrate-adapters/mcp_health` |
| `I5-11` | Parse and report `serverInfo.name` & `serverInfo.version` from valid JSON-RPC `initialize` response | `substrate-adapters/mcp_health` |
| `I5-12` | Capture first lines of `stderr` on probe failure for actionable diagnostics | `substrate-adapters/mcp_health` |
| `I5-13` | Measure and report exact MCP startup + handshake latency in milliseconds (`latency_ms`) | `substrate-adapters/mcp_health` |
| `I5-14` | Enforce strict bounded probe timeout + guaranteed `child.kill()` + `child.wait()` (zero zombie process leak) | `substrate-adapters/mcp_health` |
| `I5-15` | Classify each MCP server health status (`Healthy`, `Degraded`, `Unhealthy`, `Disabled`) | `substrate-adapters/mcp_health` |
| `I5-16` | Skip disabled MCP servers cleanly with `HealthStatus::Disabled` | `substrate-adapters/mcp_health` |
| `I5-17` | Add `substrate mcp check [--probe] [--timeout-ms N]` CLI command | `substrate-cli` |
| `I5-18` | Add `GET /api/mcp/health` HTTP endpoint returning structured `McpHealthReport` | `substrate-server` |
| `I5-19` | Integrate static MCP binary/cwd/missing-env checks into `substrate audit` | `substrate-adapters/harnesses` |
| `I5-20` | Automated integration test suite covering all 20 Iteration 5 specs (incl. real mock stdio JSON-RPC server + stdout-polluted server + hanging zombie test) | `substrate-cli/tests` |
