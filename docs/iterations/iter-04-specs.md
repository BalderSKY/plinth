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
| `I4-01` | Support `ProfileSpec.extends: Option<String>` with cycle-safe multi-level profile inheritance | `plinth-core/manifest` |
| `I4-02` | Support additive/subtractive profile deltas (`mcp_add`, `mcp_remove`, `rules_add`, `rules_remove`) | `plinth-core/manifest` |
| `I4-03` | Support `ProfileSpec.inherit_global_mcp: bool` (default `true`) allowing clean `inherit = false` isolation | `plinth-core/manifest` |
| `I4-04` | Support `[workspaces.<name>]` path-prefix rules in `env.toml` (`path_prefix`, `profile`, `git_remote_contains`) | `plinth-core/manifest` |
| `I4-05` | Longest-prefix deterministic workspace matcher `EnvManifest::resolve_profile_for_dir(dir, git_remote)` | `plinth-core/manifest` |
| `I4-06` | Support project-local `.plinth.toml` overlay file (`WorkspaceOverlay`) with `inherit: bool`, `profile`, `mcp_servers`, `rules` | `plinth-core/workspace` |
| `I4-07` | Upward directory discovery `discover_workspace_overlay(start_dir)` stopping at git root / `$HOME` | `plinth-core/workspace` |
| `I4-08` | Merge global `EnvManifest` + local `.plinth.toml` respecting `inherit = false` (zero monorepo MCP leakage) | `plinth-core/workspace` |
| `I4-09` | Compile workspace-scoped `.mcp.json`, `AGENTS.md`, and `CLAUDE.md` from single source of truth | `plinth-adapters/workspace` |
| `I4-10` | Preserve global governance rules when `inherit = true` while appending project-local rules (solving distributed override amnesia) | `plinth-core/workspace` |
| `I4-11` | Detect Git worktree roots (`.git` file vs directory) and report shared-repo worktree context in workspace status | `plinth-core/workspace` |
| `I4-12` | Add `plinth profile list` showing active profile, inheritance chain, MCP count, and estimated token savings | `plinth-cli` |
| `I4-13` | Add `plinth profile use <name>` persisting `active_profile` and applying atomically | `plinth-cli` |
| `I4-14` | Add `plinth profile resolve [dir]` printing the auto-matched profile for any directory | `plinth-cli` |
| `I4-15` | Add `plinth profile diff <a> <b>` showing exact MCP/rules/skills delta between two profiles | `plinth-cli` |
| `I4-16` | Add `plinth profile export-mcp <name>` emitting standalone `--mcp-config` JSON for Claude Code wrapper usage | `plinth-cli` |
| `I4-17` | Add `plinth workspace apply [dir]` projecting `.mcp.json` / `AGENTS.md` / `CLAUDE.md` into a workspace | `plinth-cli` |
| `I4-18` | Add `GET /api/profiles` endpoint returning all profiles with resolved MCP counts & inheritance info | `plinth-server` |
| `I4-19` | Validate profile inheritance cycles and dangling `extends` references inside `EnvManifest::validate()` | `plinth-core/manifest` |
| `I4-20` | Automated integration test suite covering all 20 Iteration 4 specs | `plinth-cli/tests` |
