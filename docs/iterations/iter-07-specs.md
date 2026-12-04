# Iteration 7 Specs — Snapshots, Selective Rollback, CAS GC & Disaster Recovery

**Sources (Real User Pain Points):**
- Reddit (`r/ClaudeCode`, `r/ClaudeAI`) & GitHub Issues:
  - Concurrent-write corruption of `~/.claude.json` causing infinite wipe/onboarding loops and spawning hundreds of broken backups
  - All-or-nothing rollbacks overwriting unrelated valid changes in other harnesses
  - Prune vs. Garbage Collection sync gaps leaving orphaned CAS blobs or accidentally deleting live blobs
  - Lack of dry-run rollback previews and pre-rollback safety snapshots

## 20 Converged Specs

| ID | Spec | Module |
| :--- | :--- | :--- |
| `I7-01` | Manual verified snapshot creation (`engine.create_manual_snapshot`) capturing all managed files | `substrate-adapters/engine` |
| `I7-02` | Refuse to mark a corrupted/truncated JSON or TOML file as a "verified" snapshot (prevents saving broken `~/.claude.json` over good backups) | `substrate-adapters/engine` |
| `I7-03` | Pre-rollback safety snapshot: automatically snapshot current live state before applying a rollback so rollback itself is undoable | `substrate-adapters/engine` |
| `I7-04` | Selective rollback by harness (`--harness <name>`) restoring only targets belonging to that harness | `substrate-adapters/engine` |
| `I7-05` | Selective rollback by exact path (`--path <file>`) restoring only a single target file | `substrate-adapters/engine` |
| `I7-06` | Dry-run rollback preview (`rollback_preview`) listing every file that would be restored/deleted without mutating disk | `substrate-adapters/engine` |
| `I7-07` | Snapshot diff (`snapshot_diff(snap_id)`) comparing snapshot SHA-256 against current live filesystem (`unchanged`, `modified`, `missing`, `created`) | `substrate-adapters/engine` |
| `I7-08` | Snapshot detail listing (`StateDb::get_snapshot_summary`) including file count and total bytes per snapshot | `substrate-core/state` |
| `I7-09` | Snapshot retention pruning (`StateDb::prune_snapshots(keep_last)`) with transactional deletion of `snapshot_files` + `snapshots` | `substrate-core/state` |
| `I7-10` | Safety guardrail on pruning: enforce `keep_last >= 1` so the last known-good snapshot is never wiped | `substrate-core/state` |
| `I7-11` | CAS Store Garbage Collection (`CasStore::gc(referenced_paths, dry_run)`) reclaiming unreferenced blobs while preserving `0555`/`0444` locks | `substrate-core/store` |
| `I7-12` | Safe reference collector gathering all live `managed_resources.store_path` + all snapshot symlink targets before CAS GC | `substrate-adapters/engine` |
| `I7-13` | Disaster salvage scanner (`salvage_candidates(home)`) inspecting Substrate snapshots + `~/.claude/backups/` for newest syntactically valid `~/.claude.json` | `substrate-adapters/engine` |
| `I7-14` | Auto-salvage restore (`salvage_file`) validating JSON/TOML syntax before atomically restoring a corrupted live config | `substrate-adapters/engine` |
| `I7-15` | Add `substrate snapshot list | create | diff <id> | prune --keep N` CLI subcommands | `substrate-cli` |
| `I7-16` | Enhance `substrate rollback` with `--harness`, `--path`, and `--dry-run` flags | `substrate-cli` |
| `I7-17` | Add `substrate gc [--keep-snapshots N] [--dry-run]` CLI command reporting reclaimed blobs & bytes | `substrate-cli` |
| `I7-18` | Add `substrate salvage [--apply]` CLI command for emergency `~/.claude.json` / `config.toml` recovery | `substrate-cli` |
| `I7-19` | Add `GET /api/snapshots/{id}/diff`, `POST /api/snapshots/create`, and `POST /api/gc` HTTP endpoints | `substrate-server` |
| `I7-20` | Automated integration test suite covering all 20 Iteration 7 specs | `substrate-cli/tests` |
