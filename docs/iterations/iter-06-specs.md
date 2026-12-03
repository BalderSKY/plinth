# Iteration 6 Specs — Cross-Machine Portability, Secret Redaction, Lockfiles & Git Bundles

**Sources (Real User Pain Points):**
- Reddit (`r/ClaudeCode`, `r/ClaudeAI`) & GitHub Issues (`ai-sync`, `hlock`, `claudebase`):
  - `~/.claude` bloats to 1.6GB+ with caches/telemetry/sessions while only ~15KB is real portable config
  - Hardcoded absolute home paths (`/home/dev/...`, `/Users/alice/...`) break across macOS / Linux / WSL2
  - Committing raw MCP API keys/PATs into Git dotfiles repos leaks live credentials
  - Team configs lack lockfiles pinning exact skill/rule/hook SHA-256 hashes and lack `CODEOWNERS` governance

## 20 Converged Specs

| ID | Spec | Module |
| :--- | :--- | :--- |
| `I6-01` | Define portable `PortableBundle` format (versioned JSON: sanitized manifest + required env vars + skill fingerprints + source OS) | `substrate-adapters/bundle` |
| `I6-02` | Automatically rewrite absolute `$HOME` prefixes in `command`, `args`, `cwd`, `store_dir`, `workspaces` to `${HOME}` on export | `substrate-adapters/bundle` |
| `I6-03` | Automatically expand `${HOME}` back to target machine's real `$HOME` on bundle import | `substrate-adapters/bundle` |
| `I6-04` | Guarantee zero plaintext secret export: scrub any detected API keys/tokens in `env`/`headers` into `${env:KEY}` placeholders | `substrate-adapters/bundle` |
| `I6-05` | Collect & emit deduplicated `required_env_vars` list in `PortableBundle` so teammates know exactly what env vars to set | `substrate-adapters/bundle` |
| `I6-06` | Strip volatile local-only data (caches, SQLite DBs, session histories) — export strictly declarative environment state | `substrate-adapters/bundle` |
| `I6-07` | Compute bundle-level SHA-256 integrity checksum (`bundle_sha256`) and verify on import | `substrate-adapters/bundle` |
| `I6-08` | Support non-destructive `--merge` import mode (preserves existing local-only MCPs/rules/profiles while adding bundle entries) | `substrate-adapters/bundle` |
| `I6-09` | Support full `--replace` import mode with automatic pre-import backup of existing `env.toml` | `substrate-adapters/bundle` |
| `I6-10` | Generate deterministic `SubstrateLockfile` (`substrate.lock.toml`) pinning SHA-256 of manifest, rules, hooks, MCP specs, and installed skills | `substrate-adapters/bundle` |
| `I6-11` | Verify live environment against `substrate.lock.toml` (`verify_lockfile`) reporting added/removed/modified items | `substrate-adapters/bundle` |
| `I6-12` | Detect cross-OS path hazards in imported bundles (e.g., `/Users/` on Linux or `/home/` on macOS) | `substrate-adapters/bundle` |
| `I6-13` | Support per-host branch/metadata tagging (`source_host`, `source_os`, `exported_at`) in `PortableBundle` | `substrate-adapters/bundle` |
| `I6-14` | Generate `.env.example` template from `required_env_vars` for instant team onboarding | `substrate-adapters/bundle` |
| `I6-15` | Generate AI-config `CODEOWNERS` snippet covering `.mcp.json`, `CLAUDE.md`, `AGENTS.md`, `.substrate.toml`, `.claude/`, `.codex/` | `substrate-adapters/bundle` |
| `I6-16` | Add `substrate bundle export [-o file]` and `substrate bundle import <file> [--merge]` CLI commands | `substrate-cli` |
| `I6-17` | Add `substrate bundle lock [-o file]` and `substrate bundle verify-lock <file>` CLI commands | `substrate-cli` |
| `I6-18` | Add `substrate bundle env-template` and `substrate bundle codeowners [--owner @team]` CLI commands | `substrate-cli` |
| `I6-19` | Add `GET /api/bundle/export` and `GET /api/bundle/lock` HTTP endpoints (always secret-redacted!) | `substrate-server` |
| `I6-20` | Automated integration test suite covering all 20 Iteration 6 specs | `substrate-cli/tests` |
