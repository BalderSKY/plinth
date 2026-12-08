use crate::magpie::inspect_magpie;
use crate::mcp_health::resolve_executable;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use plinth_core::EnvManifest;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonPidFile {
    pub pid: u32,
    pub addr: String,
    pub started_at: String,
    pub exe: String,
}

impl DaemonPidFile {
    pub fn write(data_dir: &Path, addr: &str) -> std::io::Result<Self> {
        fs::create_dir_all(data_dir)?;
        let exe = std::env::current_exe()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|_| "plinth".into());
        let rec = Self {
            pid: std::process::id(),
            addr: addr.to_string(),
            started_at: Utc::now().to_rfc3339(),
            exe,
        };
        fs::write(
            data_dir.join("daemon.pid"),
            serde_json::to_string_pretty(&rec).unwrap_or_default(),
        )?;
        Ok(rec)
    }

    pub fn load(data_dir: &Path) -> Option<Self> {
        let raw = fs::read_to_string(data_dir.join("daemon.pid")).ok()?;
        serde_json::from_str(&raw).ok()
    }
}

/// Verify whether `pid` is actually a live `plinth` (or legacy `substrate`) process (defeats PID reuse) (I10-02).
pub fn is_pid_live_plinth(pid: u32) -> bool {
    #[cfg(target_os = "linux")]
    {
        let cmdline_path = format!("/proc/{}/cmdline", pid);
        let Ok(bytes) = fs::read(&cmdline_path) else {
            return false;
        };
        if bytes.is_empty() {
            return false;
        }
        let text = String::from_utf8_lossy(&bytes);
        text.contains("plinth") || text.contains("substrate")
    }
    #[cfg(target_os = "macos")]
    {
        let Ok(out) = std::process::Command::new("ps")
            .args(["-p", &pid.to_string(), "-o", "command="])
            .output()
        else {
            return false;
        };
        if !out.status.success() {
            return false;
        }
        let text = String::from_utf8_lossy(&out.stdout);
        text.contains("plinth") || text.contains("substrate")
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = pid;
        false
    }
}

/// Clean stale `daemon.pid` if process is dead or PID was reused by a different binary (I10-03).
/// Returns `Ok(true)` if a stale file was removed, `Ok(false)` if none or still live.
pub fn clean_stale_pid_file(data_dir: &Path) -> bool {
    let pid_path = data_dir.join("daemon.pid");
    if !pid_path.exists() {
        return false;
    }
    match DaemonPidFile::load(data_dir) {
        Some(rec) if is_pid_live_plinth(rec.pid) => false,
        _ => {
            let _ = fs::remove_file(pid_path);
            true
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Ok,
    Warn,
    Fail,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DoctorCheck {
    pub name: String,
    pub status: CheckStatus,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DoctorReport {
    pub healthy: bool,
    pub is_wsl2: bool,
    pub checks: Vec<DoctorCheck>,
}

/// Comprehensive environment & daemon self-diagnostic (`plinth doctor`) (I10-06..I10-12).
pub fn run_doctor(home: &Path, data_dir: &Path) -> DoctorReport {
    let mut checks = Vec::new();

    // 1. WSL2 detection
    let is_wsl2 = fs::read_to_string("/proc/version")
        .map(|s| s.to_lowercase().contains("microsoft"))
        .unwrap_or(false);
    checks.push(DoctorCheck {
        name: "kernel_platform".into(),
        status: CheckStatus::Ok,
        detail: if is_wsl2 {
            "WSL2 Linux kernel detected".into()
        } else {
            format!("Native {} kernel", std::env::consts::OS)
        },
    });

    // 2. Manifest check
    let manifest_path = data_dir.join("env.toml");
    if !manifest_path.exists() {
        checks.push(DoctorCheck {
            name: "manifest".into(),
            status: CheckStatus::Warn,
            detail: format!("Not initialized yet at {} (run `plinth init --import-local`)", manifest_path.display()),
        });
    } else {
        match EnvManifest::load(&manifest_path) {
            Ok(m) => {
                let val = m.validate();
                if val.valid {
                    checks.push(DoctorCheck {
                        name: "manifest".into(),
                        status: if val.warnings > 0 { CheckStatus::Warn } else { CheckStatus::Ok },
                        detail: format!("Valid (v{}, profile={}, {} warning(s))", m.version, m.active_profile, val.warnings),
                    });
                } else {
                    checks.push(DoctorCheck {
                        name: "manifest".into(),
                        status: CheckStatus::Fail,
                        detail: format!("Invalid manifest: {} error(s)", val.errors),
                    });
                }
            }
            Err(e) => checks.push(DoctorCheck {
                name: "manifest".into(),
                status: CheckStatus::Fail,
                detail: format!("Parse error: {}", e),
            }),
        }
    }

    // 3. CAS store 0555 lock check
    let store_dir = data_dir.join("store");
    if store_dir.exists() {
        let mode = fs::metadata(&store_dir)
            .map(|m| m.permissions().mode() & 0o777)
            .unwrap_or(0);
        checks.push(DoctorCheck {
            name: "cas_store_lock".into(),
            status: if mode == 0o555 { CheckStatus::Ok } else { CheckStatus::Warn },
            detail: format!("{} mode={:o} (expected 555)", store_dir.display(), mode),
        });
    } else {
        checks.push(DoctorCheck {
            name: "cas_store_lock".into(),
            status: CheckStatus::Warn,
            detail: "CAS store directory not created yet".into(),
        });
    }

    // 4. SQLite DB check
    let db_path = data_dir.join("state.db");
    if db_path.exists() {
        checks.push(DoctorCheck {
            name: "sqlite_state".into(),
            status: CheckStatus::Ok,
            detail: format!("Present at {}", db_path.display()),
        });
    } else {
        checks.push(DoctorCheck {
            name: "sqlite_state".into(),
            status: CheckStatus::Warn,
            detail: "state.db not initialized yet".into(),
        });
    }

    // 5. Daemon PID / stale PID check
    match DaemonPidFile::load(data_dir) {
        Some(rec) => {
            if is_pid_live_plinth(rec.pid) {
                checks.push(DoctorCheck {
                    name: "daemon_pid".into(),
                    status: CheckStatus::Ok,
                    detail: format!("Running (pid={}, addr={})", rec.pid, rec.addr),
                });
            } else {
                checks.push(DoctorCheck {
                    name: "daemon_pid".into(),
                    status: CheckStatus::Warn,
                    detail: format!("Stale daemon.pid detected (pid={} not live plinth); will auto-clean on start", rec.pid),
                });
            }
        }
        None => checks.push(DoctorCheck {
            name: "daemon_pid".into(),
            status: CheckStatus::Ok,
            detail: "Daemon not running (no daemon.pid)".into(),
        }),
    }

    // 6. Local harness binary inventory
    let mut found = Vec::new();
    for h in ["claude", "codex", "agy", "pi", "omp", "magpie"] {
        if resolve_executable(h).is_some() {
            found.push(h);
        }
    }
    checks.push(DoctorCheck {
        name: "harnesses".into(),
        status: CheckStatus::Ok,
        detail: if found.is_empty() {
            "No harness binaries in current PATH".into()
        } else {
            format!("Detected in PATH: {}", found.join(", "))
        },
    });

    // 7. Magpie coexistence
    let mp = inspect_magpie(home);
    checks.push(DoctorCheck {
        name: "magpie_supply".into(),
        status: if mp.library_overlap_warnings.is_empty() {
            CheckStatus::Ok
        } else {
            CheckStatus::Warn
        },
        detail: if mp.detected {
            format!(
                "Detected (gateway={}, overlaps={})",
                if mp.gateway.running { "online" } else { "idle" },
                mp.library_overlap_warnings.len()
            )
        } else {
            "Not configured".into()
        },
    });

    // 8. Unprivileged sandbox capability
    let has_unshare = resolve_executable("unshare").is_some();
    checks.push(DoctorCheck {
        name: "ro_sandbox_exec".into(),
        status: if has_unshare { CheckStatus::Ok } else { CheckStatus::Warn },
        detail: if has_unshare {
            "`unshare` binary available for `plinth exec`".into()
        } else {
            "`unshare` not found in PATH".into()
        },
    });

    let healthy = !checks.iter().any(|c| c.status == CheckStatus::Fail);
    DoctorReport {
        healthy,
        is_wsl2,
        checks,
    }
}

/// Generate a resilient `systemd --user` service unit for WSL2/Linux (I10-13).
pub fn render_systemd_user_unit(bin_path: &str, addr: &str) -> String {
    format!(
        "[Unit]\n\
         Description=Plinth Immutable Agent Environment Control Plane\n\
         After=network.target\n\n\
         [Service]\n\
         Type=simple\n\
         ExecStart={bin} daemon --addr {addr} --auto-port\n\
         Restart=on-failure\n\
         RestartSec=2\n\
         Environment=RUST_LOG=plinth=info\n\n\
         [Install]\n\
         WantedBy=default.target\n",
        bin = bin_path,
        addr = addr
    )
}

/// Generate bash/zsh shell wrapper that auto-selects Plinth profile per workspace directory (I10-14).
pub fn render_shell_hook(bin_path: &str) -> String {
    format!(
        "# Add to ~/.bashrc or ~/.zshrc (generated by Plinth)\n\
         claude() {{\n\
           local prof\n\
           prof=\"$({bin} profile resolve \"$PWD\" 2>/dev/null || echo default)\"\n\
           local tmp_cfg=\"/tmp/plinth-mcp-${{prof}}-$$.json\"\n\
           {bin} profile export-mcp \"$prof\" > \"$tmp_cfg\" 2>/dev/null && \\\n\
             command claude --mcp-config \"$tmp_cfg\" \"$@\"; local rc=$?\n\
           rm -f \"$tmp_cfg\"\n\
           return $rc\n\
         }}\n",
        bin = bin_path
    )
}
