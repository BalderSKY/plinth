# Iteration 8 Specs — Guard Resilience, Tiered Policies, Pause/Resume & Circuit Breakers

**Sources (Real User Pain Points):**
- GitHub Issues & DevOps/IaC Discussions (WSL2 `inotify`, `wslwatch`, Terraform/OpenTofu drift):
  - WSL2 `/mnt/c/` 9p mounts drop `inotify` events from Windows-side edits
  - Bulk saves/installs trigger "file storms" causing false-positive auto-heal feedback loops
  - Lack of maintenance-window pause/resume (`--pause`, `--resume`) forces users to kill daemons
  - Binary global auto-heal vs alert-only lacks per-harness/per-path tiered remediation and allowlists
  - Tripped circuit breakers need live inspection and explicit reset without restarting the daemon

## 20 Converged Specs

| ID | Spec | Module |
| :--- | :--- | :--- |
| `I8-01` | Support `DriftConfig.per_harness_mode: BTreeMap<String, DriftMode>` for tiered per-harness remediation | `substrate-core/manifest` |
| `I8-02` | Support `DriftConfig.per_path_mode: BTreeMap<String, DriftMode>` for granular per-file policy overrides | `substrate-core/manifest` |
| `I8-03` | Support `DriftConfig.allowlist_paths: Vec<String>` to explicitly exempt volatile/local-experiment paths from guard remediation | `substrate-core/manifest` |
| `I8-04` | Implement deterministic policy precedence `DriftConfig::effective_mode(harness, path)` (allowlist -> per_path -> per_harness -> global) | `substrate-core/manifest` |
| `I8-05` | Support configurable `DriftConfig.debounce_ms` (default `25ms`) to coalesce rapid IDE/package-manager file storms | `substrate-core/manifest`, `substrate-guard` |
| `I8-06` | Support optional `DriftConfig.reconcile_interval_secs` periodic hash sweep (safety net for WSL2 `/mnt/` where `inotify` misses Windows edits) | `substrate-core/manifest`, `substrate-guard` |
| `I8-07` | Add live maintenance-window `GuardHandle::pause(duration: Option<Duration>)` pausing remediation without killing the daemon | `substrate-guard/watcher` |
| `I8-08` | Automatic maintenance-window expiry: timed pauses automatically resume when `pause_until` elapses | `substrate-guard/watcher` |
| `I8-09` | Add `GuardHandle::resume()` for immediate exit from maintenance window | `substrate-guard/watcher` |
| `I8-10` | Track live `GuardStatus` telemetry (`paused`, `pause_remaining_secs`, `total_heals`, `total_alerts`, `tripped_breakers`, `watched_targets`) | `substrate-guard/watcher` |
| `I8-11` | Add `GuardHandle::reset_breakers()` to clear tripped circuit breakers after user resolves external conflict | `substrate-guard/watcher` |
| `I8-12` | Log `guard_paused`, `guard_resumed`, and `breakers_reset` events to SQLite `audit_events` | `substrate-guard/watcher` |
| `I8-13` | Expose `GET /api/guard/status` HTTP endpoint returning live `GuardStatus` | `substrate-server` |
| `I8-14` | Expose `POST /api/guard/pause` (`{ duration_secs?: number }`) HTTP endpoint | `substrate-server` |
| `I8-15` | Expose `POST /api/guard/resume` HTTP endpoint | `substrate-server` |
| `I8-16` | Expose `POST /api/guard/reset-breakers` HTTP endpoint | `substrate-server` |
| `I8-17` | Detect WSL2 `/mnt/` target paths in `audit` and advise setting `reconcile_interval_secs` | `substrate-adapters/harnesses` |
| `I8-18` | Broadcast `GuardEvent` on pause/resume/breaker-reset over `/ws/events` for live Web UI updates | `substrate-guard/watcher` |
| `I8-19` | Ensure `GuardHandle::reload()` updates per-harness/per-path/allowlist drift policy live without daemon restart | `substrate-guard/watcher` |
| `I8-20` | Automated integration test suite covering all 20 Iteration 8 specs (pause/resume, timed auto-resume, tiered policy, allowlist, circuit-breaker trip & reset) | `substrate-cli/tests` |
