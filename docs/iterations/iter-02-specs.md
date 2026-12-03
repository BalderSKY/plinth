# Iteration 2 Specs — Skills Lifecycle, Cross-Harness Sync, Conflicts & Context Bloat

**Sources (Real User Pain Points):**
- Reddit `r/ClaudeCode`, `r/ChatGPTCoding`, `r/LocalLLaMA` & GitHub Issues:
  - 1,000+ line `SKILL.md` "documentation dumps" and 30–180 skills causing massive startup token tax
  - Duplicate skill discovery across `~/.agents/skills`, `~/.claude/skills`, `~/.codex/skills`, `~/.gemini/config/skills`, `~/.omp/agent/skills`
  - Overlapping/contradictory YAML frontmatter descriptions causing probabilistic trigger failures
  - Broken YAML frontmatter, hardcoded foreign machine paths (`/Users/...`), and hidden prompt-injection / exfiltration patterns in community skills
  - Lack of per-profile skill filtering (`enabled` / `disabled`) and hard startup context budget caps

## 20 Converged Specs

| ID | Spec | Module |
| :--- | :--- | :--- |
| `I2-01` | Parse real `SKILL.md` YAML frontmatter (`name`, `description`) + body line/byte metrics | `substrate-adapters/skills` |
| `I2-02` | Detect missing or malformed YAML frontmatter (`---` delimiters, missing `name` or `description`) | `substrate-adapters/skills` |
| `I2-03` | Detect "Documentation Dump" bloated skills (`>500` lines or `>24KB` body) | `substrate-adapters/skills` |
| `I2-04` | Detect bloated frontmatter descriptions (`>1200` bytes injected on every turn) | `substrate-adapters/skills` |
| `I2-05` | Detect duplicate skill names across all 5 harness skill dirs (`~/.agents/skills`, `~/.claude/skills`, `~/.codex/skills`, `~/.gemini/config/skills`, `~/.omp/agent/skills`) | `substrate-adapters/skills` |
| `I2-06` | Detect overlapping/conflicting skill descriptions via Jaccard token similarity (`>=0.55`) | `substrate-adapters/skills` |
| `I2-07` | Detect hardcoded foreign machine paths (`/Users/`, `C:\Users\`) inside `SKILL.md` | `substrate-adapters/skills` |
| `I2-08` | Static security scan of `SKILL.md` for prompt-injection & exfiltration patterns (`ignore previous instructions`, `curl ... \| sh`, `~/.ssh`, `base64 -d`) | `substrate-adapters/skills` |
| `I2-09` | Compute exact frontmatter token overhead (`actual_desc_bytes / 4`) replacing the flat 180B heuristic | `substrate-adapters/harnesses` |
| `I2-10` | Support `disabled: Vec<String>` blocklist on `SkillsSpec` alongside `enabled` allowlist | `substrate-core/manifest` |
| `I2-11` | Support per-profile `skills_enabled` & `skills_disabled` overrides on `ProfileSpec` | `substrate-core/manifest` |
| `I2-12` | Support configurable `max_startup_tokens` budget ceiling in `EnvManifest` (default `12000`) | `substrate-core/manifest` |
| `I2-13` | Support `max_mcp_tools_warn` ceiling check (e.g., warning when estimated tools approach client 128-tool cap) | `substrate-adapters/harnesses` |
| `I2-14` | Compute per-skill SHA-256 content fingerprint for drift/change tracking | `substrate-adapters/skills` |
| `I2-15` | Sort & rank top-N heaviest skills by frontmatter + body token cost in `SkillsReport` | `substrate-adapters/skills` |
| `I2-16` | Add `substrate skills list [--bloat] [--conflicts] [--security]` CLI command | `substrate-cli` |
| `I2-17` | Add `GET /api/skills` HTTP endpoint returning full `SkillsReport` | `substrate-server` |
| `I2-18` | Integrate all skill lints (bloat, duplicates, overlaps, security, broken frontmatter) into `substrate audit` | `substrate-adapters/harnesses` |
| `I2-19` | Support skill filter evaluation helper `SkillsSpec::is_skill_enabled(name)` with glob/wildcard + blocklist precedence | `substrate-core/manifest` |
| `I2-20` | Automated integration test suite covering all 20 Iteration 2 specs | `substrate-cli/tests` |
