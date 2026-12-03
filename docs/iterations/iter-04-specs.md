# Iteration 4 Specs — Workspaces, Project Overrides, Inheritance & Profile Switching

**Sources (Real User Pain Points):**
- Reddit `r/ClaudeCode`, `r/ClaudeAI` & GitHub Issues:
  - Monorepo `.mcp.json` additive leakage with no `"inherit": false` isolation flag
  - `CLAUDE.md` vs `AGENTS.md` monolithic bloat vs distributed override losing global governance
  - Global MCPs (Jira, Playwright ~13k tokens, enterprise DBs) leaking into unrelated personal repos
  - Lack of named profile inheritance (`extends`), additive/subtractive deltas, and directory-based automatic profile routing
  - Git worktree config drift across parallel agent branches

## 20 Converged Specs

| ID | Spec | Module |
| :--- | :--- | :--- |
| `I4-01` | Support `ProfileSpec.extends: Option<String>` with cycle-safe multi-level profile inheritance | `substrate-core/manifest` |
| `I4-02` | Support additive/subtractive profile deltas (`mcp_add`, `mcp_remove`, `rules_add`, `rules_remove`) | `substrate-core/manifest` |
| `I4-03` | Support `ProfileSpec.inherit_global_mcp: bool` (default `true`) allowing clean `inherit = false` isolation | `substrate-core/manifest` |
| `I4-04` | Support `[workspaces.<name>]` path-prefix rules in `env.toml` (`path_prefix`, `profile`, `git_remote_contains`) | `substrate-core/manifest` |
| `I4-05` | Longest-prefix deterministic workspace matcher `EnvManifest::resolve_profile_for_dir(dir, git_remote)` | `substrate-core/manifest` |
| `I4-06` | Support project-local `.substrate.toml` overlay file (`WorkspaceOverlay`) with `inherit: bool`, `profile`, `mcp_servers`, `rules` | `substrate-core/workspace` |
| `I4-07` | Upward directory discovery `discover_workspace_overlay(start_dir)` stopping at git root / `$HOME` | `substrate-core/workspace` |
| `I4-08` | Merge global `EnvManifest` + local `.substrate.toml` respecting `inherit = false` (zero monorepo MCP leakage) | `substrate-core/workspace` |
| `I4-09` | Compile workspace-scoped `.mcp.json`, `AGENTS.md`, and `CLAUDE.md` from single source of truth | `substrate-adapters/workspace` |
| `I4-10` | Preserve global governance rules when `inherit = true` while appending project-local rules (solving distributed override amnesia) | `substrate-core/workspace` |
| `I4-11` | Detect Git worktree roots (`.git` file vs directory) and report shared-repo worktree context in workspace status | `substrate-core/workspace` |
| `I4-12` | Add `substrate profile list` showing active profile, inheritance chain, MCP count, and estimated token savings | `substrate-cli` |
| `I4-13` | Add `substrate profile use <name>` persisting `active_profile` and applying atomically | `substrate-cli` |
| `I4-14` | Add `substrate profile resolve [dir]` printing the auto-matched profile for any directory | `substrate-cli` |
| `I4-15` | Add `substrate profile diff <a> <b>` showing exact MCP/rules/skills delta between two profiles | `substrate-cli` |
| `I4-16` | Add `substrate profile export-mcp <name>` emitting standalone `--mcp-config` JSON for Claude Code wrapper usage | `substrate-cli` |
| `I4-17` | Add `substrate workspace apply [dir]` projecting `.mcp.json` / `AGENTS.md` / `CLAUDE.md` into a workspace | `substrate-cli` |
| `I4-18` | Add `GET /api/profiles` endpoint returning all profiles with resolved MCP counts & inheritance info | `substrate-server` |
| `I4-19` | Validate profile inheritance cycles and dangling `extends` references inside `EnvManifest::validate()` | `substrate-core/manifest` |
| `I4-20` | Automated integration test suite covering all 20 Iteration 4 specs | `substrate-cli/tests` |
