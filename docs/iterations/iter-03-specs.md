# Iteration 3 Specs — Hooks, Guardrails, Codex Trust Sync & Security

**Sources (Real User Pain Points):**
- Reddit `r/ClaudeCode`, `r/ChatGPTCoding` & GitHub Issues:
  - `PreToolUse` hooks exiting with `exit 1` silently fail to block (both Claude Code and Codex require `exit 2` + `stderr`)
  - Scripts reading `$TOOL_INPUT` env var instead of JSON `stdin` fail silently in Codex
  - Broad `allow` (`Bash(*)`) overriding `deny`/`ask` in Claude `settings.json`
  - Hook responses returning `permissionDecision: "allow"` bypassing native deny rules
  - Undocumented `hasTrustDialogHooksAccepted` / silent hook injection into `.claude/settings.json`
  - Agents bypassing naive regex guards via `python3 -c "shutil.rmtree"`, `base64 -d`, `cd` path evasion, or editing the hook script itself
  - Codex `hooks.json` entries requiring `trusted_hash` in `config.toml`

## 20 Converged Specs

| ID | Spec | Module |
| :--- | :--- | :--- |
| `I3-01` | Built-in native Rust `PreToolUse` guardrail evaluator (`evaluate_hook_stdin`) reading JSON from `stdin` (no truncation) | `plinth-adapters/hooks` |
| `I3-02` | `plinth hook-check` CLI command exiting with exact code `2` + reason on `stderr` when blocked, `0` when allowed | `plinth-cli` |
| `I3-03` | Block agent self-modification of protected environment paths (`~/.plinth`, `~/.claude/settings.json`, `~/.codex/hooks.json`, `~/.gemini/config/hooks.json`) in bash commands | `plinth-adapters/hooks` |
| `I3-04` | Block destructive filesystem commands (`rm -rf /`, `rm -rf ~`, `rm -rf $HOME`) including path/wrapper evasion (`/bin/rm`, `env rm`, `nohup rm`) | `plinth-adapters/hooks` |
| `I3-05` | Block interpreter-based destructive bypasses (`python3 -c ... rmtree`, `perl -e ... unlink`, `node -e ... rmSync`) | `plinth-adapters/hooks` |
| `I3-06` | Block obfuscated execution (`base64 -d \| sh/bash`, `curl ... \| sh/bash`, `wget ... \| sh/bash`) | `plinth-adapters/hooks` |
| `I3-07` | Block destructive git commands (`git push --force` / `-f`, `git reset --hard`, `git clean -fd`) | `plinth-adapters/hooks` |
| `I3-08` | Block secret-file exfiltration via Bash (`cat .env`, `cat ~/.ssh/id_rsa`, `grep ... .env`) closing the Claude Read/Bash tool-mismatch gap | `plinth-adapters/hooks` |
| `I3-09` | Block `Write`/`Edit` tool calls targeting protected Plinth/harness guardrail paths (`tool_input.file_path` / `path`) | `plinth-adapters/hooks` |
| `I3-10` | Configurable `GuardrailsSpec` in `env.toml` (allow extra custom `blocked_patterns`, `protected_paths`, `allow_force_push` toggle) | `plinth-core/manifest` |
| `I3-11` | Static hook linter: detect `exit 1` without `exit 2` in referenced hook scripts (`exit_code_trap`) | `plinth-adapters/hooks` |
| `I3-12` | Static hook linter: detect `$TOOL_INPUT` env var usage in Codex hooks (`stdin_vs_env_trap`) | `plinth-adapters/hooks` |
| `I3-13` | Static hook linter: detect broad `Bash(*)` in Claude `permissions.allow` overriding `deny`/`ask` (`allow_overrides_deny`) | `plinth-adapters/hooks` |
| `I3-14` | Static hook linter: detect dangerous `permissionDecision: "allow"` or `hasTrustDialogHooksAccepted` in settings/hooks | `plinth-adapters/hooks` |
| `I3-15` | Static hook linter: verify referenced hook script files exist, are executable, and warn if world/group-writable (`hook_script_writable`) | `plinth-adapters/hooks` |
| `I3-16` | Inspect Codex `hooks.json` vs `config.toml` `[hooks.state.*]` count & missing trust entries (`codex_hook_trust`) | `plinth-adapters/hooks` |
| `I3-17` | Integrate all hook security & correctness lints into `plinth audit` | `plinth-adapters/harnesses` |
| `I3-18` | Add `plinth hooks audit` and `plinth hooks generate-guard` (outputs ready-to-wire `PreToolUse` JSON snippet pointing to `plinth hook-check`) | `plinth-cli` |
| `I3-19` | Add `GET /api/hooks` HTTP endpoint returning hook lint & guardrail policy report | `plinth-server` |
| `I3-20` | Automated integration test suite covering all 20 Iteration 3 specs (including real `exit 2` subprocess check) | `plinth-cli/tests` |
