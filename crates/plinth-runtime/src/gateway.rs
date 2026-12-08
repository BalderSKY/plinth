use anyhow::{anyhow, Context, Result};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use plinth_core::{resolve_env_refs, EnvManifest, McpServerSpec, McpTransport, StateDb};

const PROBE_FAILURE_COOLDOWN: Duration = Duration::from_secs(30);
const DEFAULT_SEARCH_TIMEOUT_SECS: u64 = 3;

#[derive(Debug, Clone)]
pub struct SessionLease {
    pub spec: McpServerSpec,
    pub expires_at: Instant,
    pub ttl_secs: u64,
    pub reason: String,
    pub pin_hotbar: bool,
    pub scope: String,
}

type ProcKey = (String, Option<String>);

pub(crate) struct DownstreamClient {
    spec: McpServerSpec,
    child: Child,
    stdin: ChildStdin,
    lines_rx: mpsc::Receiver<Option<String>>,
    next_id: u64,
    cached_tools: Option<Vec<Value>>,
}

impl DownstreamClient {
    fn spawn(spec: &McpServerSpec, timeout: Duration) -> Result<Self> {
        let cmd_str = spec
            .command
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("stdio MCP server missing `command`"))?;

        let mut cmd = Command::new(cmd_str);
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

        let mut child = cmd
            .spawn()
            .with_context(|| format!("failed spawning downstream MCP `{}`", cmd_str))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("failed capturing stdin for `{}`", cmd_str))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow!("failed capturing stdout for `{}`", cmd_str))?;
        if let Some(stderr) = child.stderr.take() {
            // Drain stderr on a background thread so a noisy child never blocks on pipe capacity.
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stderr);
                let mut sink = String::new();
                while reader.read_line(&mut sink).unwrap_or(0) > 0 {
                    sink.clear();
                }
            });
        }

        let (tx, rx) = mpsc::channel::<Option<String>>();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut line = String::new();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => {
                        let _ = tx.send(None);
                        break;
                    }
                    Ok(_) => {
                        if tx.send(Some(line)).is_err() {
                            break;
                        }
                    }
                }
            }
        });

        let mut client = Self {
            spec: spec.clone(),
            child,
            stdin,
            lines_rx: rx,
            next_id: 1,
            cached_tools: None,
        };

        let _init_res = client.call_raw(
            "initialize",
            json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {
                    "name": "plinth-gateway",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }),
            timeout,
        )?;
        let _ = client.notify_raw("notifications/initialized", json!({}));

        Ok(client)
    }

    fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    fn notify_raw(&mut self, method: &str, params: Value) -> Result<()> {
        let msg = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        });
        writeln!(self.stdin, "{}", msg)?;
        self.stdin.flush()?;
        Ok(())
    }

    fn call_raw(&mut self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        let req = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        writeln!(self.stdin, "{}", req)?;
        self.stdin.flush()?;

        let deadline = Instant::now() + timeout;
        let expected_id = json!(id);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                anyhow::bail!("downstream MCP `{}` timed out", method);
            }
            match self.lines_rx.recv_timeout(remaining) {
                Ok(Some(line)) => {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
                        continue;
                    };
                    if val.get("id") != Some(&expected_id) {
                        continue;
                    }
                    if let Some(err) = val.get("error") {
                        anyhow::bail!("downstream MCP `{}` error: {}", method, err);
                    }
                    return Ok(val.get("result").cloned().unwrap_or_else(|| json!({})));
                }
                Ok(None) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                    anyhow::bail!("downstream MCP exited before replying to `{}`", method);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    anyhow::bail!("downstream MCP `{}` timed out", method);
                }
            }
        }
    }

    fn list_tools(&mut self, timeout: Duration) -> Result<Vec<Value>> {
        if let Some(cached) = &self.cached_tools {
            return Ok(cached.clone());
        }
        let res = self.call_raw("tools/list", json!({}), timeout)?;
        let tools = res
            .get("tools")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        self.cached_tools = Some(tools.clone());
        Ok(tools)
    }
}

impl Drop for DownstreamClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub struct GatewayRuntime {
    pub session_leases: BTreeMap<String, SessionLease>,
    downstream_procs: HashMap<ProcKey, Arc<Mutex<DownstreamClient>>>,
    failed_probes: HashMap<ProcKey, (Instant, String)>,
    cached_db: Option<(std::path::PathBuf, StateDb)>,
}

impl GatewayRuntime {
    pub fn new() -> Self {
        Self {
            session_leases: BTreeMap::new(),
            downstream_procs: HashMap::new(),
            failed_probes: HashMap::new(),
            cached_db: None,
        }
    }

    /// Return a cached `StateDb` handle for `data_dir`, avoiding repeated open + DDL per request.
    pub fn get_or_open_db(&mut self, data_dir: &Path) -> Result<StateDb> {
        let db_path = data_dir.join("state.db");
        if let Some((cached_path, db)) = &self.cached_db {
            if cached_path == &db_path {
                return Ok(db.clone());
            }
        }
        let db = StateDb::open(&db_path)?;
        self.cached_db = Some((db_path, db.clone()));
        Ok(db)
    }

    fn remove_procs_for_server(&mut self, name: &str) {
        self.downstream_procs.retain(|(srv, _), _| srv != name);
        self.failed_probes.retain(|(srv, _), _| srv != name);
    }

    pub fn prune_expired_leases(&mut self) -> bool {
        let now = Instant::now();
        let mut expired = Vec::new();
        let mut hotbar_changed = false;
        for (name, lease) in &self.session_leases {
            if lease.expires_at <= now {
                expired.push(name.clone());
                if lease.pin_hotbar {
                    hotbar_changed = true;
                }
            }
        }
        for name in expired {
            self.session_leases.remove(&name);
            self.remove_procs_for_server(&name);
        }
        hotbar_changed
    }

    pub fn mount_lease(
        &mut self,
        name: String,
        spec: McpServerSpec,
        ttl_secs: u64,
        pin_hotbar: bool,
        reason: String,
    ) {
        self.mount_lease_with_scope(
            name,
            spec,
            ttl_secs,
            pin_hotbar,
            "read_only".to_string(),
            reason,
        );
    }

    pub fn mount_lease_with_scope(
        &mut self,
        name: String,
        spec: McpServerSpec,
        ttl_secs: u64,
        pin_hotbar: bool,
        scope: String,
        reason: String,
    ) {
        let ttl = ttl_secs.max(1);
        self.failed_probes.retain(|(srv, _), _| srv != &name);
        let default_key = (name.clone(), None);
        let spec_changed = self
            .downstream_procs
            .get(&default_key)
            .and_then(|c| c.lock().ok().map(|g| g.spec != spec))
            .unwrap_or(false);
        if spec_changed {
            self.remove_procs_for_server(&name);
        }
        let norm_scope = if scope.eq_ignore_ascii_case("write") {
            "write".to_string()
        } else {
            "read_only".to_string()
        };
        self.session_leases.insert(
            name,
            SessionLease {
                spec,
                expires_at: Instant::now() + Duration::from_secs(ttl),
                ttl_secs: ttl,
                reason,
                pin_hotbar,
                scope: norm_scope,
            },
        );
    }

    pub fn release_lease(&mut self, name: &str) -> Option<SessionLease> {
        self.remove_procs_for_server(name);
        self.session_leases.remove(name)
    }

    fn is_self_gateway(name: &str, spec: &McpServerSpec) -> bool {
        if name == "plinth" || name == "substrate" {
            return true;
        }
        matches!(
            spec.command
                .as_deref()
                .and_then(|c| Path::new(c).file_name().and_then(|s| s.to_str())),
            Some("plinth" | "substrate")
        ) && spec.args.iter().any(|a| a == "mcp-serve")
    }

    fn normalize_cwd(cwd: Option<&str>) -> Option<String> {
        cwd.map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    }

    /// Derive effective `McpServerSpec` for a `(server, cwd)` invocation.
    /// For `aoci`, automatically injects `--repo <cwd>` before `mcp` if not already set so
    /// multi-repo gateway calls never bleed into the wrong working directory.
    pub fn spec_with_cwd(server: &str, spec: &McpServerSpec, cwd: Option<&str>) -> McpServerSpec {
        let Some(dir) = Self::normalize_cwd(cwd) else {
            return spec.clone();
        };
        let mut eff = spec.clone();
        eff.cwd = Some(dir.clone());
        let is_aoci = server.eq_ignore_ascii_case("aoci")
            || spec
                .command
                .as_deref()
                .and_then(|c| Path::new(c).file_name().and_then(|s| s.to_str()))
                == Some("aoci");
        if is_aoci && !eff.args.iter().any(|a| a == "--repo" || a.starts_with("--repo=")) {
            let mut new_args = Vec::with_capacity(eff.args.len() + 2);
            new_args.push("--repo".to_string());
            new_args.push(dir);
            new_args.extend(eff.args);
            eff.args = new_args;
        }
        eff
    }

    fn resolve_effective_servers(
        &mut self,
        manifest: &EnvManifest,
    ) -> BTreeMap<String, (McpServerSpec, bool, bool)> {
        self.prune_expired_leases();
        let resolved = manifest.resolved(None);
        let mut out = BTreeMap::new();

        for (name, spec) in resolved.mcp_servers {
            if !spec.enabled || Self::is_self_gateway(&name, &spec) {
                continue;
            }
            let is_hotbar = manifest.gateway.hotbar.iter().any(|h| h == &name);
            out.insert(name, (spec, false, is_hotbar));
        }

        for (name, lease) in &self.session_leases {
            if !lease.spec.enabled || Self::is_self_gateway(name, &lease.spec) {
                continue;
            }
            // Under KV-Cache prefix_stable_mode, ephemeral session leases must NOT dynamically
            // mutate the top-level hotbar / tools/list mid-session. They remain immediately
            // callable via plinth_tool_search & plinth_tool_invoke in the conversation tail.
            let is_hotbar = if manifest.gateway.prefix_stable_mode {
                manifest.gateway.hotbar.iter().any(|h| h == name)
            } else {
                lease.pin_hotbar || manifest.gateway.hotbar.iter().any(|h| h == name)
            };
            out.insert(name.clone(), (lease.spec.clone(), true, is_hotbar));
        }

        out
    }

    pub fn active_hotbar_fingerprint(
        &mut self,
        manifest: &EnvManifest,
    ) -> BTreeMap<String, McpServerSpec> {
        self.resolve_effective_servers(manifest)
            .into_iter()
            .filter(|(_, (_, _, is_hotbar))| *is_hotbar)
            .map(|(k, (spec, _, _))| (k, spec))
            .collect()
    }

    fn tool_allowed(spec: &McpServerSpec, tool_name: &str) -> bool {
        if !spec.enabled_tools.is_empty() && !spec.enabled_tools.iter().any(|t| t == tool_name) {
            return false;
        }
        if spec.disabled_tools.iter().any(|t| t == tool_name) {
            return false;
        }
        true
    }

    fn ensure_client_handle(
        &mut self,
        key: ProcKey,
        spec: &McpServerSpec,
        timeout: Duration,
    ) -> Result<Arc<Mutex<DownstreamClient>>> {
        let needs_respawn = match self.downstream_procs.get(&key) {
            Some(arc) => match arc.lock() {
                Ok(mut guard) => guard.spec != *spec || !guard.is_alive(),
                Err(_) => true,
            },
            None => true,
        };
        if needs_respawn {
            self.downstream_procs.remove(&key);
            let client = DownstreamClient::spawn(spec, timeout)?;
            let arc = Arc::new(Mutex::new(client));
            self.downstream_procs.insert(key.clone(), arc.clone());
            self.failed_probes.remove(&key);
            return Ok(arc);
        }
        Ok(self.downstream_procs.get(&key).unwrap().clone())
    }

    fn is_probe_cooled_down(&self, key: &ProcKey) -> bool {
        if let Some((failed_at, _)) = self.failed_probes.get(key) {
            return failed_at.elapsed() < PROBE_FAILURE_COOLDOWN;
        }
        false
    }

    fn fetch_stdio_tools_with_timeout(
        &mut self,
        name: &str,
        spec: &McpServerSpec,
        timeout: Duration,
    ) -> Result<Vec<Value>> {
        let key = (name.to_string(), None);
        if self.is_probe_cooled_down(&key) {
            let reason = self
                .failed_probes
                .get(&key)
                .map(|(_, r)| r.clone())
                .unwrap_or_else(|| "probe circuit breaker open".into());
            anyhow::bail!("cached probe failure cooldown for `{}`: {}", name, reason);
        }
        match self.ensure_client_handle(key.clone(), spec, timeout) {
            Ok(arc) => {
                let mut guard = arc.lock().map_err(|_| anyhow!("downstream lock poisoned"))?;
                match guard.list_tools(timeout) {
                    Ok(tools) => Ok(tools),
                    Err(e) => {
                        self.failed_probes.insert(key, (Instant::now(), e.to_string()));
                        Err(e)
                    }
                }
            }
            Err(e) => {
                self.failed_probes.insert(key, (Instant::now(), e.to_string()));
                Err(e)
            }
        }
    }

    /// Warm multiple uncached stdio servers in parallel using a bounded discovery timeout.
    fn warm_stdio_servers_parallel(
        &mut self,
        candidates: &[(String, McpServerSpec)],
    ) -> HashMap<String, Vec<Value>> {
        let mut results: HashMap<String, Vec<Value>> = HashMap::new();
        let mut to_spawn: Vec<(String, McpServerSpec, Duration)> = Vec::new();

        for (srv_name, spec) in candidates {
            let key = (srv_name.clone(), None);
            if let Some(arc) = self.downstream_procs.get(&key) {
                if let Ok(mut guard) = arc.lock() {
                    if guard.spec == *spec && guard.is_alive() {
                        if let Some(cached) = &guard.cached_tools {
                            results.insert(srv_name.clone(), cached.clone());
                            continue;
                        }
                    }
                }
            }
            if self.is_probe_cooled_down(&key) {
                continue;
            }
            let secs = spec
                .timeout_secs
                .unwrap_or(DEFAULT_SEARCH_TIMEOUT_SECS)
                .min(DEFAULT_SEARCH_TIMEOUT_SECS)
                .max(1);
            to_spawn.push((srv_name.clone(), spec.clone(), Duration::from_secs(secs)));
        }

        if to_spawn.is_empty() {
            return results;
        }

        let spawned: Vec<(String, Result<(DownstreamClient, Vec<Value>)>)> =
            std::thread::scope(|scope| {
                let handles: Vec<_> = to_spawn
                    .into_iter()
                    .map(|(srv_name, spec, timeout)| {
                        scope.spawn(move || {
                            let res = DownstreamClient::spawn(&spec, timeout).and_then(|mut c| {
                                let tools = c.list_tools(timeout)?;
                                Ok((c, tools))
                            });
                            (srv_name, res)
                        })
                    })
                    .collect();
                handles
                    .into_iter()
                    .filter_map(|h| h.join().ok())
                    .collect()
            });

        for (srv_name, res) in spawned {
            let key = (srv_name.clone(), None);
            match res {
                Ok((client, tools)) => {
                    self.failed_probes.remove(&key);
                    self.downstream_procs
                        .insert(key, Arc::new(Mutex::new(client)));
                    results.insert(srv_name, tools);
                }
                Err(e) => {
                    self.failed_probes
                        .insert(key, (Instant::now(), e.to_string()));
                }
            }
        }

        results
    }

    pub fn hotbar_tools(&mut self, manifest: &EnvManifest) -> Vec<Value> {
        let effective = self.resolve_effective_servers(manifest);
        let stdio_hotbar: Vec<(String, McpServerSpec)> = effective
            .iter()
            .filter(|(_, (spec, _, is_hotbar))| {
                *is_hotbar && spec.inferred_transport() == McpTransport::Stdio
            })
            .map(|(k, (spec, _, _))| (k.clone(), spec.clone()))
            .collect();
        let mut tool_map = self.warm_stdio_servers_parallel(&stdio_hotbar);

        let mut out = Vec::new();
        for (srv_name, (spec, _leased, is_hotbar)) in effective {
            if !is_hotbar || spec.inferred_transport() != McpTransport::Stdio {
                continue;
            }
            let tools = match tool_map.remove(&srv_name) {
                Some(t) => t,
                None => {
                    let timeout = Duration::from_secs(spec.timeout_secs.unwrap_or(5).max(1));
                    let Ok(t) = self.fetch_stdio_tools_with_timeout(&srv_name, &spec, timeout)
                    else {
                        continue;
                    };
                    t
                }
            };
            for t in tools {
                let Some(t_name) = t.get("name").and_then(|v| v.as_str()) else {
                    continue;
                };
                if t_name.is_empty() || !Self::tool_allowed(&spec, t_name) {
                    continue;
                }
                let desc = t.get("description").and_then(|v| v.as_str()).unwrap_or("");
                let input_schema = t
                    .get("inputSchema")
                    .cloned()
                    .unwrap_or_else(|| json!({ "type": "object" }));
                out.push(json!({
                    "name": format!("{}__{}", srv_name, t_name),
                    "description": format!("[{}] {}", srv_name, desc),
                    "inputSchema": input_schema,
                }));
            }
        }
        out
    }

    pub fn resolve_hotbar_tool_call(
        &mut self,
        manifest: &EnvManifest,
        prefixed_name: &str,
    ) -> Option<(String, String)> {
        let effective = self.resolve_effective_servers(manifest);
        for (srv_name, (_, _, is_hotbar)) in &effective {
            if !*is_hotbar {
                continue;
            }
            if let Some(tool) = prefixed_name.strip_prefix(&format!("{}__", srv_name)) {
                if !tool.is_empty() {
                    return Some((srv_name.clone(), tool.to_string()));
                }
            }
        }
        None
    }

    pub fn search_tools(&mut self, manifest: &EnvManifest, query: &str, limit: usize) -> Value {
        self.search_tools_filtered(manifest, None, query, limit)
    }

    /// Fast, non-blocking tool search:
    /// 1. If `server_filter` is set, only probes that server.
    /// 2. Else if `query` matches one or more active server names, probes ONLY those matching
    ///    servers instead of cold-spawning unrelated heavy servers to pad up to `limit`.
    /// 3. Probes uncached stdio servers in parallel with a 3s timeout & 30s failure cooldown.
    pub fn search_tools_filtered(
        &mut self,
        manifest: &EnvManifest,
        server_filter: Option<&str>,
        query: &str,
        limit: usize,
    ) -> Value {
        let cap = limit.max(1);
        let q_low = query.trim().to_ascii_lowercase();
        let srv_filter_low = server_filter
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase());
        let effective = self.resolve_effective_servers(manifest);

        let selected_servers: Vec<(String, McpServerSpec, bool)> = if let Some(sf) = &srv_filter_low
        {
            effective
                .into_iter()
                .filter(|(name, _)| name.to_ascii_lowercase() == *sf)
                .map(|(k, (spec, leased, _))| (k, spec, leased))
                .collect()
        } else if !q_low.is_empty() {
            let exact_or_name_hits: Vec<(String, McpServerSpec, bool)> = effective
                .iter()
                .filter(|(name, _)| name.to_ascii_lowercase().contains(&q_low))
                .map(|(k, (spec, leased, _))| (k.clone(), spec.clone(), *leased))
                .collect();
            if !exact_or_name_hits.is_empty() {
                exact_or_name_hits
            } else {
                effective
                    .into_iter()
                    .map(|(k, (spec, leased, _))| (k, spec, leased))
                    .collect()
            }
        } else {
            effective
                .into_iter()
                .map(|(k, (spec, leased, _))| (k, spec, leased))
                .collect()
        };

        let stdio_targets: Vec<(String, McpServerSpec)> = selected_servers
            .iter()
            .filter(|(_, spec, _)| spec.inferred_transport() == McpTransport::Stdio)
            .map(|(k, spec, _)| (k.clone(), spec.clone()))
            .collect();
        let mut stdio_tools = self.warm_stdio_servers_parallel(&stdio_targets);

        let mut cards = Vec::new();
        for (srv_name, spec, leased) in selected_servers {
            if cards.len() >= cap {
                break;
            }
            match spec.inferred_transport() {
                McpTransport::Stdio => {
                    let Some(tools) = stdio_tools.remove(&srv_name) else {
                        continue;
                    };
                    for t in tools {
                        let Some(t_name) = t.get("name").and_then(|v| v.as_str()) else {
                            continue;
                        };
                        if t_name.is_empty() || !Self::tool_allowed(&spec, t_name) {
                            continue;
                        }
                        let desc = t.get("description").and_then(|v| v.as_str()).unwrap_or("");
                        let matches = q_low.is_empty()
                            || srv_name.to_ascii_lowercase().contains(&q_low)
                            || t_name.to_ascii_lowercase().contains(&q_low)
                            || desc.to_ascii_lowercase().contains(&q_low);
                        if matches {
                            cards.push(json!({
                                "server": srv_name,
                                "tool": t_name,
                                "description": desc,
                                "inputSchema": t.get("inputSchema").cloned().unwrap_or_else(|| json!({ "type": "object" })),
                                "leased": leased,
                            }));
                            if cards.len() >= cap {
                                break;
                            }
                        }
                    }
                }
                McpTransport::Http | McpTransport::Sse => {
                    let raw_url = spec.url.as_deref().unwrap_or("");
                    let (url, _) = resolve_env_refs(raw_url);
                    let t_str = if spec.inferred_transport() == McpTransport::Sse {
                        "sse"
                    } else {
                        "http"
                    };
                    if !spec.enabled_tools.is_empty() {
                        for t_name in &spec.enabled_tools {
                            if spec.disabled_tools.iter().any(|d| d == t_name) {
                                continue;
                            }
                            let matches = q_low.is_empty()
                                || srv_name.to_ascii_lowercase().contains(&q_low)
                                || t_name.to_ascii_lowercase().contains(&q_low);
                            if matches {
                                cards.push(json!({
                                    "server": srv_name,
                                    "tool": t_name,
                                    "description": format!("Declared tool on remote {} MCP ({})", t_str, url),
                                    "inputSchema": { "type": "object" },
                                    "leased": leased,
                                }));
                                if cards.len() >= cap {
                                    break;
                                }
                            }
                        }
                    } else if q_low.is_empty()
                        || srv_name.to_ascii_lowercase().contains(&q_low)
                        || url.to_ascii_lowercase().contains(&q_low)
                    {
                        cards.push(json!({
                            "server": srv_name,
                            "tool": "*",
                            "description": format!("Remote {} MCP server ({})", t_str, url),
                            "inputSchema": { "type": "object" },
                            "leased": leased,
                        }));
                    }
                }
            }
        }

        json!({
            "query": query,
            "server": server_filter,
            "count": cards.len(),
            "tools": cards,
        })
    }

    fn is_write_like_tool(tool_name: &str) -> bool {
        let low = tool_name.trim().to_ascii_lowercase();
        let exact = [
            "write", "delete", "remove", "drop", "exec", "shell", "bash", "run", "deploy", "push",
            "mutate",
        ];
        if exact.contains(&low.as_str()) {
            return true;
        }
        let prefixes = [
            "write_",
            "delete_",
            "remove_",
            "drop_",
            "rm_",
            "unlink_",
            "exec_",
            "run_shell",
            "run_command",
            "deploy_",
            "force_push",
            "git_push",
            "mutate_",
            "chmod",
            "chown",
            "kill_",
            "terminate_",
        ];
        prefixes.iter().any(|p| low.starts_with(p))
    }

    pub fn is_server_in_hotbar(&mut self, manifest: &EnvManifest, server: &str) -> bool {
        self.resolve_effective_servers(manifest)
            .get(server)
            .map(|(_, _, is_hotbar)| *is_hotbar)
            .unwrap_or(false)
    }

    pub fn invoke_tool(
        &mut self,
        manifest: &EnvManifest,
        server: &str,
        tool: &str,
        arguments: Value,
    ) -> Result<(bool, Value)> {
        self.invoke_tool_with_cwd(manifest, server, tool, arguments, None)
    }

    pub fn invoke_tool_with_cwd(
        &mut self,
        manifest: &EnvManifest,
        server: &str,
        tool: &str,
        arguments: Value,
        cwd: Option<&str>,
    ) -> Result<(bool, Value)> {
        let effective = self.resolve_effective_servers(manifest);
        let (base_spec, leased, _) = effective
            .get(server)
            .cloned()
            .ok_or_else(|| anyhow!("MCP server `{}` is not active or leased", server))?;

        if leased {
            if let Some(lease) = self.session_leases.get(server) {
                if lease.scope != "write" && Self::is_write_like_tool(tool) {
                    anyhow::bail!(
                        "lease policy blocked mutating tool `{}` on read_only session lease `{}`; requires human-approved write scope or persisted manifest entry",
                        tool,
                        server
                    );
                }
            }
        }

        if !Self::tool_allowed(&base_spec, tool) {
            anyhow::bail!(
                "tool `{}` is blocked by enabled_tools/disabled_tools policy on `{}`",
                tool,
                server
            );
        }

        let norm_cwd = Self::normalize_cwd(cwd);
        let spec = Self::spec_with_cwd(server, &base_spec, norm_cwd.as_deref());
        let timeout = Duration::from_secs(spec.timeout_secs.unwrap_or(15).max(1));

        match spec.inferred_transport() {
            McpTransport::Stdio => {
                let key = (server.to_string(), norm_cwd);
                self.failed_probes.remove(&key);
                let client_arc = self.ensure_client_handle(key, &spec, timeout)?;
                let mut client = client_arc
                    .lock()
                    .map_err(|_| anyhow!("downstream client lock poisoned"))?;
                let res = client.call_raw(
                    "tools/call",
                    json!({
                        "name": tool,
                        "arguments": arguments,
                    }),
                    timeout,
                )?;
                Ok((leased, res))
            }
            McpTransport::Http | McpTransport::Sse => {
                let raw_url = spec
                    .url
                    .as_deref()
                    .ok_or_else(|| anyhow!("remote MCP `{}` missing `url`", server))?;
                let (url, _) = resolve_env_refs(raw_url);
                let payload = json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "tools/call",
                    "params": {
                        "name": tool,
                        "arguments": arguments,
                    }
                });
                let mut cmd = Command::new("curl");
                cmd.args([
                    "-fsSL",
                    "--connect-timeout",
                    "4",
                    "--max-time",
                    &timeout.as_secs().to_string(),
                    "-H",
                    "Content-Type: application/json",
                ]);
                for (k, v) in &spec.headers {
                    let (rv, _) = resolve_env_refs(v);
                    cmd.args(["-H", &format!("{}: {}", k, rv)]);
                }
                cmd.args(["-d", &payload.to_string(), &url]);
                let out = cmd.output().context("failed invoking remote MCP via curl")?;
                if !out.status.success() {
                    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                    anyhow::bail!("remote MCP `{}` HTTP call failed: {}", server, stderr);
                }
                let val: Value = serde_json::from_slice(&out.stdout)
                    .context("invalid JSON-RPC response from remote MCP")?;
                if let Some(err) = val.get("error") {
                    anyhow::bail!("downstream MCP `tools/call` error: {}", err);
                }
                Ok((leased, val.get("result").cloned().unwrap_or_else(|| json!({}))))
            }
        }
    }

    /// Acquire a per-(server, cwd) client handle & validated invocation plan while holding the
    /// gateway mutex only briefly, then execute the actual downstream I/O outside the lock!
    pub(crate) fn prepare_concurrent_invoke(
        &mut self,
        manifest: &EnvManifest,
        server: &str,
        tool: &str,
        cwd: Option<&str>,
    ) -> Result<(bool, bool, McpServerSpec, Option<Arc<Mutex<DownstreamClient>>>)> {
        let effective = self.resolve_effective_servers(manifest);
        let (base_spec, leased, in_hotbar) = effective
            .get(server)
            .cloned()
            .ok_or_else(|| anyhow!("MCP server `{}` is not active or leased", server))?;

        if leased {
            if let Some(lease) = self.session_leases.get(server) {
                if lease.scope != "write" && Self::is_write_like_tool(tool) {
                    anyhow::bail!(
                        "lease policy blocked mutating tool `{}` on read_only session lease `{}`; requires human-approved write scope or persisted manifest entry",
                        tool,
                        server
                    );
                }
            }
        }
        if !Self::tool_allowed(&base_spec, tool) {
            anyhow::bail!(
                "tool `{}` is blocked by enabled_tools/disabled_tools policy on `{}`",
                tool,
                server
            );
        }

        let norm_cwd = Self::normalize_cwd(cwd);
        let spec = Self::spec_with_cwd(server, &base_spec, norm_cwd.as_deref());
        let key = (server.to_string(), norm_cwd);
        self.failed_probes.remove(&key);
        let existing_handle = if spec.inferred_transport() == McpTransport::Stdio {
            self.downstream_procs.get(&key).cloned()
        } else {
            None
        };
        Ok((leased, in_hotbar, spec, existing_handle))
    }

    pub(crate) fn execute_prepared_invoke(
        gateway: &Arc<Mutex<Self>>,
        server: &str,
        tool: &str,
        arguments: Value,
        cwd: Option<&str>,
        leased: bool,
        spec: McpServerSpec,
        existing_handle: Option<Arc<Mutex<DownstreamClient>>>,
    ) -> Result<(bool, Value)> {
        let timeout = Duration::from_secs(spec.timeout_secs.unwrap_or(15).max(1));
        match spec.inferred_transport() {
            McpTransport::Stdio => {
                let norm_cwd = Self::normalize_cwd(cwd);
                let client_arc = match existing_handle {
                    Some(arc) => {
                        let alive_and_same = arc
                            .lock()
                            .map(|mut g| g.spec == spec && g.is_alive())
                            .unwrap_or(false);
                        if alive_and_same {
                            arc
                        } else {
                            let client = DownstreamClient::spawn(&spec, timeout)?;
                            let fresh = Arc::new(Mutex::new(client));
                            if let Ok(mut gw) = gateway.lock() {
                                gw.downstream_procs
                                    .insert((server.to_string(), norm_cwd), fresh.clone());
                            }
                            fresh
                        }
                    }
                    None => {
                        let client = DownstreamClient::spawn(&spec, timeout)?;
                        let fresh = Arc::new(Mutex::new(client));
                        if let Ok(mut gw) = gateway.lock() {
                            gw.downstream_procs
                                .insert((server.to_string(), norm_cwd), fresh.clone());
                        }
                        fresh
                    }
                };
                let mut client = client_arc
                    .lock()
                    .map_err(|_| anyhow!("downstream client lock poisoned"))?;
                let res = client.call_raw(
                    "tools/call",
                    json!({
                        "name": tool,
                        "arguments": arguments,
                    }),
                    timeout,
                )?;
                Ok((leased, res))
            }
            McpTransport::Http | McpTransport::Sse => {
                let raw_url = spec
                    .url
                    .as_deref()
                    .ok_or_else(|| anyhow!("remote MCP `{}` missing `url`", server))?;
                let (url, _) = resolve_env_refs(raw_url);
                let payload = json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "tools/call",
                    "params": {
                        "name": tool,
                        "arguments": arguments,
                    }
                });
                let mut cmd = Command::new("curl");
                cmd.args([
                    "-fsSL",
                    "--connect-timeout",
                    "4",
                    "--max-time",
                    &timeout.as_secs().to_string(),
                    "-H",
                    "Content-Type: application/json",
                ]);
                for (k, v) in &spec.headers {
                    let (rv, _) = resolve_env_refs(v);
                    cmd.args(["-H", &format!("{}: {}", k, rv)]);
                }
                cmd.args(["-d", &payload.to_string(), &url]);
                let out = cmd.output().context("failed invoking remote MCP via curl")?;
                if !out.status.success() {
                    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                    anyhow::bail!("remote MCP `{}` HTTP call failed: {}", server, stderr);
                }
                let val: Value = serde_json::from_slice(&out.stdout)
                    .context("invalid JSON-RPC response from remote MCP")?;
                if let Some(err) = val.get("error") {
                    anyhow::bail!("downstream MCP `tools/call` error: {}", err);
                }
                Ok((leased, val.get("result").cloned().unwrap_or_else(|| json!({}))))
            }
        }
    }
}
