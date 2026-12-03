use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use substrate_core::{extract_env_refs, resolve_env_refs, EnvManifest, McpServerSpec};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HealthStatus {
    Healthy,
    Degraded,
    Unhealthy,
    Disabled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpServerHealth {
    pub name: String,
    pub status: HealthStatus,
    pub resolved_binary: Option<PathBuf>,
    pub missing_env_vars: Vec<String>,
    pub stdout_polluted: bool,
    pub server_info: Option<String>,
    pub latency_ms: Option<f64>,
    pub issues: Vec<String>,
    pub stderr_excerpt: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpHealthReport {
    pub total: usize,
    pub healthy: usize,
    pub degraded: usize,
    pub unhealthy: usize,
    pub disabled: usize,
    pub servers: Vec<McpServerHealth>,
}

/// Resolve an executable either by absolute/relative path or searching `$PATH` (I5-01, I5-02).
pub fn resolve_executable(cmd: &str) -> Option<PathBuf> {
    let p = Path::new(cmd);
    if p.is_absolute() || cmd.contains('/') {
        return is_exec_file(p).then(|| p.to_path_buf());
    }
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let cand = dir.join(cmd);
        if is_exec_file(&cand) {
            return Some(cand);
        }
    }
    None
}

fn is_exec_file(p: &Path) -> bool {
    p.is_file()
        && std::fs::metadata(p)
            .map(|m| (m.permissions().mode() & 0o111) != 0)
            .unwrap_or(false)
}

fn collect_missing_env_vars(spec: &McpServerSpec) -> Vec<String> {
    let mut missing = Vec::new();
    let mut check_str = |s: &str| {
        for var in extract_env_refs(s) {
            if std::env::var(&var).is_err() && !missing.contains(&var) {
                missing.push(var);
            }
        }
    };
    if let Some(u) = &spec.url {
        check_str(u);
    }
    for v in spec.env.values() {
        check_str(v);
    }
    for v in spec.headers.values() {
        check_str(v);
    }
    for var in &spec.env_vars {
        if std::env::var(var).is_err() && !missing.contains(var) {
            missing.push(var.clone());
        }
    }
    missing
}

fn parse_host_port(url: &str) -> Option<(String, u16)> {
    let (default_port, rest) = if let Some(r) = url.strip_prefix("https://") {
        (443u16, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (80u16, r)
    } else {
        return None;
    };
    let authority = rest.split('/').next()?.split('?').next()?;
    if authority.is_empty() {
        return None;
    }
    if let Some((h, p)) = authority.rsplit_once(':') {
        let port = p.parse::<u16>().ok()?;
        Some((h.to_string(), port))
    } else {
        Some((authority.to_string(), default_port))
    }
}

/// Live stdio JSON-RPC 2.0 `initialize` handshake probe with stdout pollution detection & zero-zombie cleanup (I5-09..I5-14).
pub fn probe_stdio_server(
    bin: &Path,
    spec: &McpServerSpec,
    timeout: Duration,
) -> (bool, bool, Option<String>, f64, Option<String>, Option<String>) {
    let t0 = Instant::now();
    let mut cmd = Command::new(bin);
    cmd.args(&spec.args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(cwd) = &spec.cwd {
        cmd.current_dir(cwd);
    }
    for (k, v) in &spec.env {
        let (rv, _) = resolve_env_refs(v);
        cmd.env(k, rv);
    }

    let Ok(mut child) = cmd.spawn() else {
        return (
            false,
            false,
            None,
            t0.elapsed().as_secs_f64() * 1000.0,
            Some("failed to spawn child process".into()),
            None,
        );
    };

    // Send MCP initialize request
    if let Some(mut stdin) = child.stdin.take() {
        let init_req = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"substrate-probe","version":"0.1.0"}}}"#;
        let _ = writeln!(stdin, "{}", init_req);
        let _ = stdin.flush();
    }

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let (tx, rx) = mpsc::channel::<(bool, bool, Option<String>)>();
    if let Some(out) = stdout {
        std::thread::spawn(move || {
            let reader = BufReader::new(out);
            let mut polluted = false;
            let mut valid_rpc = false;
            let mut server_info = None;
            for line in reader.lines().take(20) {
                let Ok(l) = line else { break };
                let trimmed = l.trim();
                if trimmed.is_empty() {
                    continue;
                }
                match serde_json::from_str::<Value>(trimmed) {
                    Ok(v) if v.get("jsonrpc").and_then(|x| x.as_str()) == Some("2.0") => {
                        valid_rpc = v.get("result").is_some();
                        if let Some(si) = v.get("result").and_then(|r| r.get("serverInfo")) {
                            let n = si.get("name").and_then(|x| x.as_str()).unwrap_or("unknown");
                            let ver = si.get("version").and_then(|x| x.as_str()).unwrap_or("");
                            server_info = Some(if ver.is_empty() {
                                n.to_string()
                            } else {
                                format!("{}@{}", n, ver)
                            });
                        }
                        break;
                    }
                    _ => {
                        polluted = true;
                    }
                }
            }
            let _ = tx.send((valid_rpc, polluted, server_info));
        });
    }

    let probe_res = rx.recv_timeout(timeout);
    let latency_ms = t0.elapsed().as_secs_f64() * 1000.0;

    // Guaranteed cleanup — zero zombie processes (I5-14)
    let _ = child.kill();
    let _ = child.wait();

    // Non-blocking / bounded stderr read so grandchild processes holding stderr FD never stall the probe
    let stderr_excerpt = stderr.and_then(|mut se| {
        let (stx, srx) = mpsc::channel::<String>();
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = std::io::Read::read_to_string(&mut se, &mut s);
            let _ = stx.send(s);
        });
        srx.recv_timeout(Duration::from_millis(30)).ok().and_then(|s| {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.lines().take(3).collect::<Vec<_>>().join(" | "))
            }
        })
    });

    match probe_res {
        Ok((valid_rpc, polluted, info)) => (valid_rpc, polluted, info, latency_ms, None, stderr_excerpt),
        Err(_) => (
            false,
            false,
            None,
            latency_ms,
            Some(format!("handshake timed out after {}ms", timeout.as_millis())),
            stderr_excerpt,
        ),
    }
}

/// Evaluate health of all MCP servers in manifest (static checks + optional live probe) (I5-01..I5-16).
pub fn check_mcp_health(manifest: &EnvManifest, live_probe: bool, timeout_ms: u64) -> McpHealthReport {
    let resolved = manifest.resolved(None);
    let timeout = Duration::from_millis(timeout_ms.max(100));
    let mut servers = Vec::new();

    for (name, spec) in &resolved.mcp_servers {
        if !spec.enabled {
            servers.push(McpServerHealth {
                name: name.clone(),
                status: HealthStatus::Disabled,
                resolved_binary: None,
                missing_env_vars: vec![],
                stdout_polluted: false,
                server_info: None,
                latency_ms: None,
                issues: vec![],
                stderr_excerpt: None,
            });
            continue;
        }

        let mut issues = Vec::new();
        let mut unhealthy = false;
        let mut resolved_bin = None;
        let mut stdout_polluted = false;
        let mut server_info = None;
        let mut latency_ms = None;
        let mut stderr_excerpt = None;

        // I5-06: Missing env vars
        let missing_env = collect_missing_env_vars(spec);
        if !missing_env.is_empty() {
            issues.push(format!("Missing required env vars: {}", missing_env.join(", ")));
        }

        // I5-05: CWD validation
        if let Some(cwd) = &spec.cwd {
            if !Path::new(cwd).is_dir() {
                unhealthy = true;
                issues.push(format!("Configured cwd `{}` does not exist or is not a directory", cwd));
            }
        }

        if let Some(url) = &spec.url {
            // I5-07, I5-08: URL validation + optional TCP probe
            let (resolved_url, _) = resolve_env_refs(url);
            match parse_host_port(&resolved_url) {
                Some((host, port)) => {
                    if live_probe {
                        let t0 = Instant::now();
                        let addr_res = (host.as_str(), port).to_socket_addrs().ok().and_then(|mut it| it.next());
                        match addr_res {
                            Some(addr) => match TcpStream::connect_timeout(&addr, timeout) {
                                Ok(_) => {
                                    latency_ms = Some(t0.elapsed().as_secs_f64() * 1000.0);
                                }
                                Err(e) => {
                                    unhealthy = true;
                                    issues.push(format!("TCP connect failed to {}:{}: {}", host, port, e));
                                }
                            },
                            None => {
                                unhealthy = true;
                                issues.push(format!("DNS resolution failed for {}", host));
                            }
                        }
                    }
                }
                None => {
                    unhealthy = true;
                    issues.push(format!("Invalid remote MCP URL `{}` (must be http:// or https://)", resolved_url));
                }
            }
        } else if let Some(cmd) = &spec.command {
            // I5-01..I5-04: Binary resolution, bare PATH warning, nvm/fnm detection
            if !Path::new(cmd).is_absolute() && matches!(cmd.as_str(), "npx" | "node" | "uv" | "uvx" | "python" | "python3") {
                issues.push(format!("Bare relative command `{}` may fail with spawn ENOENT in GUI apps; consider absolute path", cmd));
            }
            match resolve_executable(cmd) {
                Some(bin) => {
                    let bin_s = bin.to_string_lossy();
                    if bin_s.contains("/.nvm/") || bin_s.contains("/.fnm/") {
                        issues.push(format!("Binary resolves inside nvm/fnm shim ({}); GUI clients may pick a different version", bin_s));
                    }
                    if live_probe {
                        let (ok, polluted, info, lat, err, se) = probe_stdio_server(&bin, spec, timeout);
                        stdout_polluted = polluted;
                        server_info = info;
                        latency_ms = Some(lat);
                        stderr_excerpt = se;
                        if polluted {
                            issues.push("Non-JSON bytes detected on stdout (stdout pollution breaks JSON-RPC 2.0 framing)".into());
                        }
                        if let Some(e) = err {
                            unhealthy = true;
                            issues.push(e);
                        } else if !ok {
                            unhealthy = true;
                            issues.push("Server did not return a valid JSON-RPC 2.0 initialize result".into());
                        }
                    }
                    resolved_bin = Some(bin);
                }
                None => {
                    unhealthy = true;
                    issues.push(format!("Executable `{}` not found in PATH or not executable (spawn ENOENT)", cmd));
                }
            }
        } else {
            unhealthy = true;
            issues.push("Neither `command` nor `url` configured".into());
        }

        let status = if unhealthy || stdout_polluted {
            HealthStatus::Unhealthy
        } else if !issues.is_empty() {
            HealthStatus::Degraded
        } else {
            HealthStatus::Healthy
        };

        servers.push(McpServerHealth {
            name: name.clone(),
            status,
            resolved_binary: resolved_bin,
            missing_env_vars: missing_env,
            stdout_polluted,
            server_info,
            latency_ms,
            issues,
            stderr_excerpt,
        });
    }

    let healthy = servers.iter().filter(|s| s.status == HealthStatus::Healthy).count();
    let degraded = servers.iter().filter(|s| s.status == HealthStatus::Degraded).count();
    let unhealthy = servers.iter().filter(|s| s.status == HealthStatus::Unhealthy).count();
    let disabled = servers.iter().filter(|s| s.status == HealthStatus::Disabled).count();

    McpHealthReport {
        total: servers.len(),
        healthy,
        degraded,
        unhealthy,
        disabled,
        servers,
    }
}
