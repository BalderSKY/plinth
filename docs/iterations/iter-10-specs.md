# Iteration 10 Specs — CLI DX, Doctor Self-Check, Stale PID Recovery, Service Templates & Final Audit

**Sources (Real User Pain Points):**
- GitHub Issues (WSL2 `systemd --user`, daemon lifecycle & CLI DX):
  - Stale `.pid` files after abrupt WSL2 VM termination causing false "already running" errors or PID-reuse collisions
  - Mirrored networking loopback port conflicts stalling daemon startup
  - Missing `doctor` self-check command to diagnose manifest, SQLite, CAS store locks, harness binaries, and `unshare` support in one shot
  - Manual boilerplate required to write `systemd --user` units or shell auto-profile wrappers

## 20 Converged Specs

| ID | Spec | Module |
| :--- | :--- | :--- |
| `I10-01` | Structured `DaemonPidFile` (`~/.substrate/daemon.pid` JSON with `pid`, `addr`, `started_at`, `exe`) | `substrate-adapters/doctor` |
| `I10-02` | Liveness + identity verification (`is_pid_live_substrate`) checking `/proc/<pid>/cmdline` to defeat PID reuse after WSL2 restart | `substrate-adapters/doctor` |
| `I10-03` | Automatic stale PID cleanup (`clean_stale_pid_file`) removing dead/mismatched `daemon.pid` before startup | `substrate-adapters/doctor` |
| `I10-04` | Port-conflict resilience (`bind_with_fallback`): if default port is occupied and `--auto-port` is enabled, bind next free port (`+1..+20`) | `substrate-server` |
| `I10-05` | Clean `daemon.pid` write on startup and removal on graceful shutdown | `substrate-cli` |
| `I10-06` | `run_doctor(home, data_dir)` comprehensive self-diagnostic engine returning `DoctorReport` with `CheckStatus` (`Ok`/`Warn`/`Fail`) | `substrate-adapters/doctor` |
| `I10-07` | Doctor check: manifest presence & `EnvManifest::validate()` schema/secret check | `substrate-adapters/doctor` |
| `I10-08` | Doctor check: CAS store `0555` directory lock verification | `substrate-adapters/doctor` |
| `I10-09` | Doctor check: SQLite `state.db` existence & `PRAGMA quick_check` integrity | `substrate-adapters/doctor` |
| `I10-10` | Doctor check: live vs stale daemon PID detection | `substrate-adapters/doctor` |
| `I10-11` | Doctor check: local harness binary inventory (`claude`, `codex`, `agy`, `pi`, `omp`, `magpie`) | `substrate-adapters/doctor` |
| `I10-12` | Doctor check: WSL2 kernel detection (`/proc/version` contains `microsoft`) & `unshare` binary presence | `substrate-adapters/doctor` |
| `I10-13` | `render_systemd_user_unit(bin_path, addr)` generating resilient `substrate.service` unit (`Restart=on-failure`, `RestartSec=2`) | `substrate-adapters/doctor` |
| `I10-14` | `render_shell_hook(bin_path)` generating bash/zsh auto-profile wrapper function for `claude` | `substrate-adapters/doctor` |
| `I10-15` | Add `substrate doctor [--json]` CLI subcommand | `substrate-cli` |
| `I10-16` | Add `substrate service systemd [--addr ...]` and `substrate service shell-hook` CLI subcommands | `substrate-cli` |
| `I10-17` | Add `--auto-port` flag to `substrate daemon` / `substrate web` | `substrate-cli` |
| `I10-18` | Add `GET /api/doctor` HTTP endpoint exposing `DoctorReport` | `substrate-server` |
| `I10-19` | Rebuild final optimized single release binary (`target/release/substrate`) with updated 6-tab React Web Console embedded | workspace |
| `I10-20` | Automated integration test suite covering all 20 Iteration 10 specs + full 10-iteration regression pass | `substrate-cli/tests` |
