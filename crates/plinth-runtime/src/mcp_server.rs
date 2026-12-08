use crate::gateway::GatewayRuntime;
use anyhow::{anyhow, Context, Result};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use plinth_adapters::{
    assess_supply_chain, bootstrap_workspace, build_market_catalog, check_mcp_health,
    evolve_vault_skill, execute_prepared_blueprint_apply, execute_prepared_market_install,
    inspect_pstack_global, inspect_workspace, list_and_discover_workspaces,
    prepare_blueprint_apply, prepare_market_install, read_vault_skill, run_workspace_aoci_action,
    scan_skills, search_vault_skills, slugify_workspace_id, BusinessDomain, MarketItemKind,
    ProjectionEngine, WorkspaceBootstrapOpts,
};
use plinth_core::{
    analyze_full_working_set, expand_home, maybe_queue_working_set_proposal,
    set_skill_enabled_in_manifest, AgentApiMode, EnvManifest, McpServerSpec, McpTransport,
    WorkspaceRule,
};

pub fn run_mcp_stdio_server(home: PathBuf, data_dir: PathBuf) -> Result<()> {
    let stdin = io::stdin();
    let out = Arc::new(Mutex::new(io::BufWriter::new(io::stdout())));
    let gateway = Arc::new(Mutex::new(GatewayRuntime::new()));
    let mut workers = Vec::new();

    for line_res in stdin.lock().lines() {
        let line = match line_res {
            Ok(l) => l,
            Err(_) => break,
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                let err_resp = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("Parse error: {}", e) }
                });
                if let Ok(mut w) = out.lock() {
                    let _ = writeln!(w, "{}", err_resp);
                    let _ = w.flush();
                }
                continue;
            }
        };

        // Reap finished worker threads to keep thread count bounded
        workers.retain(|h: &std::thread::JoinHandle<()>| !h.is_finished());

        let home_c = home.clone();
        let data_c = data_dir.clone();
        let gw_c = gateway.clone();
        let out_c = out.clone();
        workers.push(std::thread::spawn(move || {
            let (resp_opt, notifications) =
                handle_jsonrpc_message_concurrent(&home_c, &data_c, &gw_c, &req);
            if resp_opt.is_some() || !notifications.is_empty() {
                if let Ok(mut w) = out_c.lock() {
                    if let Some(resp) = resp_opt {
                        let _ = writeln!(w, "{}", resp);
                    }
                    for notif in notifications {
                        let _ = writeln!(w, "{}", notif);
                    }
                    let _ = w.flush();
                }
            }
        }));
    }

    for h in workers {
        let _ = h.join();
    }
    Ok(())
}

fn handle_jsonrpc_message_concurrent(
    home: &Path,
    data_dir: &Path,
    gateway: &Arc<Mutex<GatewayRuntime>>,
    req: &Value,
) -> (Option<Value>, Vec<Value>) {
    let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let id = req.get("id").cloned();
    if id.is_none() || method.starts_with("notifications/") {
        return (None, Vec::new());
    }
    let id_val = id.unwrap_or(Value::Null);
    let manifest_path = data_dir.join("env.toml");

    // Fast-path concurrent downstream invocation: release the gateway mutex BEFORE waiting
    // on downstream stdio/HTTP I/O so slow tools never head-of-line block other calls!
    if method == "tools/call" {
        let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
        let tool_name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let args = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let manifest = EnvManifest::load(&manifest_path).unwrap_or_default();

        if tool_name == "plinth_tool_invoke" {
            let result = (|| -> Result<Value> {
                let server = args
                    .get("server")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .context("`server` is required and cannot be empty")?;
                let tool = args
                    .get("tool")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .context("`tool` is required and cannot be empty")?;
                let arguments = args
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let cwd = args
                    .get("cwd")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());

                let (leased, in_hotbar, spec, existing_handle, db_opt) = {
                    let mut gw = gateway
                        .lock()
                        .map_err(|_| anyhow!("gateway mutex poisoned"))?;
                    let (leased, in_hotbar, spec, handle) =
                        gw.prepare_concurrent_invoke(&manifest, server, tool, cwd)?;
                    let db_opt = gw.get_or_open_db(data_dir).ok();
                    (leased, in_hotbar, spec, handle, db_opt)
                };

                let (leased, res) = GatewayRuntime::execute_prepared_invoke(
                    gateway,
                    server,
                    tool,
                    arguments,
                    cwd,
                    leased,
                    spec,
                    existing_handle,
                )?;
                if let Some(db) = db_opt {
                    let _ = db.record_tool_trace(server, tool, !in_hotbar, in_hotbar, leased);
                }
                Ok(json!({
                    "server": server,
                    "tool": tool,
                    "cwd": cwd,
                    "leased": leased,
                    "was_cold_miss": !in_hotbar,
                    "result": res,
                }))
            })();

            let wrapped = match result {
                Ok(payload) => json!({
                    "content": [{
                        "type": "text",
                        "text": serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string())
                    }],
                    "isError": false
                }),
                Err(err) => json!({
                    "content": [{
                        "type": "text",
                        "text": serde_json::to_string_pretty(&json!({ "error": err.to_string() }))
                            .unwrap_or_else(|_| err.to_string())
                    }],
                    "isError": true
                }),
            };
            return (
                Some(json!({
                    "jsonrpc": "2.0",
                    "id": id_val,
                    "result": wrapped
                })),
                Vec::new(),
            );
        }

        // Also allow concurrent hotbar `<server>__<tool>` calls without holding gateway lock across I/O
        let hotbar_resolved = gateway
            .lock()
            .ok()
            .and_then(|mut gw| gw.resolve_hotbar_tool_call(&manifest, tool_name));
        if let Some((srv, ds_tool)) = hotbar_resolved {
            let call_res = (|| -> Result<Value> {
                let (leased, _in_hotbar, spec, existing_handle, db_opt) = {
                    let mut gw = gateway
                        .lock()
                        .map_err(|_| anyhow!("gateway mutex poisoned"))?;
                    let (leased, in_hotbar, spec, handle) =
                        gw.prepare_concurrent_invoke(&manifest, &srv, &ds_tool, None)?;
                    let db_opt = gw.get_or_open_db(data_dir).ok();
                    (leased, in_hotbar, spec, handle, db_opt)
                };
                let (leased, ds_res) = GatewayRuntime::execute_prepared_invoke(
                    gateway,
                    &srv,
                    &ds_tool,
                    args,
                    None,
                    leased,
                    spec,
                    existing_handle,
                )?;
                if let Some(db) = db_opt {
                    let _ = db.record_tool_trace(&srv, &ds_tool, false, true, leased);
                }
                Ok(ds_res)
            })();
            let result = match call_res {
                Ok(ds_res) => {
                    if ds_res.get("content").is_some() {
                        ds_res
                    } else {
                        json!({
                            "content": [{
                                "type": "text",
                                "text": serde_json::to_string_pretty(&ds_res).unwrap_or_else(|_| ds_res.to_string())
                            }],
                            "isError": false
                        })
                    }
                }
                Err(err) => json!({
                    "content": [{
                        "type": "text",
                        "text": serde_json::to_string_pretty(&json!({ "error": err.to_string() }))
                            .unwrap_or_else(|_| err.to_string())
                    }],
                    "isError": true
                }),
            };
            return (
                Some(json!({
                    "jsonrpc": "2.0",
                    "id": id_val,
                    "result": result
                })),
                Vec::new(),
            );
        }
    }

    match gateway.lock() {
        Ok(mut gw) => handle_jsonrpc_message(home, data_dir, &mut gw, req),
        Err(_) => (
            Some(json!({
                "jsonrpc": "2.0",
                "id": id_val,
                "error": { "code": -32603, "message": "gateway mutex poisoned" }
            })),
            Vec::new(),
        ),
    }
}

pub fn handle_jsonrpc_message(
    home: &Path,
    data_dir: &Path,
    gateway: &mut GatewayRuntime,
    req: &Value,
) -> (Option<Value>, Vec<Value>) {
    let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let id = req.get("id").cloned();

    // JSON-RPC notifications have no `id` and must NOT produce a response.
    if id.is_none() || method.starts_with("notifications/") {
        return (None, Vec::new());
    }
    let id_val = id.unwrap_or(Value::Null);
    let manifest_path = data_dir.join("env.toml");

    match method {
        "initialize" => {
            let manifest = EnvManifest::load(&manifest_path).unwrap_or_default();
            let list_changed_cap = !manifest.gateway.prefix_stable_mode;
            (
                Some(json!({
                    "jsonrpc": "2.0",
                    "id": id_val,
                    "result": {
                        "protocolVersion": "2024-11-05",
                        "capabilities": {
                            "tools": { "listChanged": list_changed_cap }
                        },
                        "serverInfo": {
                            "name": "plinth",
                            "version": env!("CARGO_PKG_VERSION")
                        },
                        "instructions": "Plinth Hybrid Hot-Swap MCP Gateway & Equipment Bay (KV-Cache Prefix-Stable by default): search/invoke downstream MCP tools in the conversation tail via plinth_tool_search & plinth_tool_invoke, mount least-privilege read_only session leases (default persist=false) or persist to env.toml with atomic snapshots and instant rollback."
                    }
                })),
                Vec::new(),
            )
        }
        "ping" => (
            Some(json!({
                "jsonrpc": "2.0",
                "id": id_val,
                "result": {}
            })),
            Vec::new(),
        ),
        "tools/list" => {
            let mut tools = match tool_definitions() {
                Value::Array(arr) => arr,
                _ => Vec::new(),
            };
            let manifest = EnvManifest::load(&manifest_path).unwrap_or_default();
            tools.extend(gateway.hotbar_tools(&manifest));
            (
                Some(json!({
                    "jsonrpc": "2.0",
                    "id": id_val,
                    "result": {
                        "tools": tools
                    }
                })),
                Vec::new(),
            )
        }
        "tools/call" => {
            let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
            let tool_name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));

            let manifest = EnvManifest::load(&manifest_path).unwrap_or_default();
            if let Some((srv, ds_tool)) = gateway.resolve_hotbar_tool_call(&manifest, tool_name) {
                let result = match gateway.invoke_tool(&manifest, &srv, &ds_tool, args) {
                    Ok((leased, ds_res)) => {
                        record_gateway_trace(gateway, data_dir, &srv, &ds_tool, false, true, leased);
                        if ds_res.get("content").is_some() {
                            ds_res
                        } else {
                            json!({
                                "content": [{
                                    "type": "text",
                                    "text": serde_json::to_string_pretty(&ds_res).unwrap_or_else(|_| ds_res.to_string())
                                }],
                                "isError": false
                            })
                        }
                    }
                    Err(err) => json!({
                        "content": [{
                            "type": "text",
                            "text": serde_json::to_string_pretty(&json!({
                                "error": err.to_string()
                            })).unwrap_or_else(|_| err.to_string())
                        }],
                        "isError": true
                    }),
                };
                return (
                    Some(json!({
                        "jsonrpc": "2.0",
                        "id": id_val,
                        "result": result
                    })),
                    Vec::new(),
                );
            }

            let mut list_changed = false;
            let result = match dispatch_tool(
                home,
                data_dir,
                gateway,
                tool_name,
                &args,
                &mut list_changed,
            ) {
                Ok(payload) => json!({
                    "content": [{
                        "type": "text",
                        "text": serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string())
                    }],
                    "isError": false
                }),
                Err(err) => json!({
                    "content": [{
                        "type": "text",
                        "text": serde_json::to_string_pretty(&json!({
                            "error": err.to_string()
                        })).unwrap_or_else(|_| err.to_string())
                    }],
                    "isError": true
                }),
            };
            let after_manifest = EnvManifest::load(&manifest_path).unwrap_or(manifest);
            let notifications = if list_changed && !after_manifest.gateway.prefix_stable_mode {
                vec![json!({
                    "jsonrpc": "2.0",
                    "method": "notifications/tools/list_changed"
                })]
            } else {
                Vec::new()
            };
            (
                Some(json!({
                    "jsonrpc": "2.0",
                    "id": id_val,
                    "result": result
                })),
                notifications,
            )
        }
        other => (
            Some(json!({
                "jsonrpc": "2.0",
                "id": id_val,
                "error": {
                    "code": -32601,
                    "message": format!("Method not found: {}", other)
                }
            })),
            Vec::new(),
        ),
    }
}

fn tool_definitions() -> Value {
    let mut tools = match json!([
        {
            "name": "plinth_status",
            "description": "Inspect live Plinth loadout status across all harnesses (Claude, Codex, Antigravity, OMP, Pi), active profile, drift count, and agent_api policy.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "plinth_mcp_list",
            "description": "List all declared MCP servers in ~/.plinth/env.toml along with enabled state, transport, harnesses, and any tool filters.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "plinth_mcp_probe",
            "description": "Check MCP server health (binary resolution, missing env vars, and optional live JSON-RPC 2.0 handshake + stdout pollution detection).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "probe": { "type": "boolean", "description": "Perform live stdio JSON-RPC initialize + tools/list handshake (default false)." },
                    "timeout_ms": { "type": "integer", "description": "Probe timeout in milliseconds (default 3000)." }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "plinth_skills_list",
            "description": "Inspect installed skills in ~/.agents/skills, enabled/disabled state, and estimated startup token cost.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "plinth_profile_list",
            "description": "List all declared loadout profiles (e.g. default, lean, full), active profile, and effective MCP sets.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "plinth_plan",
            "description": "Dry-run diff comparing ~/.plinth/env.toml against live harness configs without writing any files.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "plinth_equip_mcp",
            "description": "Mount an ephemeral Session Lease (default persist=false) or permanently equip/configure/disable/remove an MCP server (persist=true) with schema & supply-chain checks, snapshots, and audit logging.",
            "inputSchema": {
                "type": "object",
                "required": ["name", "action"],
                "properties": {
                    "name": { "type": "string", "description": "MCP server key name (e.g. codegraph, context7, deepwiki)." },
                    "action": { "type": "string", "enum": ["upsert", "enable", "disable", "remove"], "description": "Equipment action to perform." },
                    "transport": { "type": "string", "enum": ["stdio", "http", "sse"] },
                    "command": { "type": "string" },
                    "args": { "type": "array", "items": { "type": "string" } },
                    "cwd": { "type": "string" },
                    "url": { "type": "string" },
                    "headers": { "type": "object", "additionalProperties": { "type": "string" } },
                    "env": { "type": "object", "additionalProperties": { "type": "string" } },
                    "env_vars": { "type": "array", "items": { "type": "string" } },
                    "timeout_secs": { "type": "integer" },
                    "harnesses": { "type": "array", "items": { "type": "string" }, "description": "Target harnesses, e.g. [\"claude\",\"codex\",\"antigravity\",\"omp\"]." },
                    "enabled_tools": { "type": "array", "items": { "type": "string" } },
                    "disabled_tools": { "type": "array", "items": { "type": "string" } },
                    "clear_tool_filters": { "type": "boolean", "description": "Clear both enabled_tools and disabled_tools restrictions." },
                    "persist": { "type": "boolean", "description": "Persist to env.toml and harness configs (default false: mounts an ephemeral Session Lease)." },
                    "ttl_secs": { "type": "integer", "description": "Session lease TTL in seconds (default from [gateway].default_lease_ttl_secs)." },
                    "scope": { "type": "string", "enum": ["read_only", "write"], "description": "Lease permission scope (default read_only; requesting write requires human approval when forbid_self_privilege_escalation is enabled)." },
                    "pin_hotbar": { "type": "boolean", "description": "Request hotbar pinning (suppressed mid-session when prefix_stable_mode=true to preserve KV-Cache prefix)." },
                    "reason": { "type": "string", "description": "Short reason recorded in snapshot & audit trail." }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "plinth_switch_profile",
            "description": "Switch the active loadout profile (e.g. default / lean / full), snapshot, and project changes across harnesses.",
            "inputSchema": {
                "type": "object",
                "required": ["profile"],
                "properties": {
                    "profile": { "type": "string", "description": "Profile name declared in [profiles.*]." },
                    "reason": { "type": "string", "description": "Reason recorded in snapshot & audit trail." }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "plinth_toggle_skill",
            "description": "Enable or disable a skill name or glob pattern (e.g. 'r3f-*') in [skills], snapshot, and apply.",
            "inputSchema": {
                "type": "object",
                "required": ["skill", "enabled"],
                "properties": {
                    "skill": { "type": "string", "description": "Skill name or glob pattern." },
                    "enabled": { "type": "boolean", "description": "true to allow/unblock, false to add to disabled blocklist." },
                    "reason": { "type": "string" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "plinth_rollback",
            "description": "Byte-level rollback of env.toml and host configs to the previous (or specified) snapshot.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "snapshot_id": { "type": "string", "description": "Optional snapshot ID (defaults to latest)." },
                    "harness": { "type": "string", "description": "Optional harness filter." },
                    "dry_run": { "type": "boolean", "description": "Preview rollback without restoring files." }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "plinth_market_search",
            "description": "Search configured external marketplaces, curated Armory catalog, and local warehouse by business domain, kind, or keyword.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Optional search keyword matching id, name, summary, or tags." },
                    "domain": { "type": "string", "enum": ["engineering", "research", "design", "security", "ops", "all"], "description": "Optional business domain filter." },
                    "kind": { "type": "string", "enum": ["mcp", "skill", "all"], "description": "Optional item kind filter (mcp or skill)." },
                    "refresh": { "type": "boolean", "description": "Fetch fresh catalog metadata from remote HTTP/Git sources (default false)." }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "plinth_market_install",
            "description": "Mount an MCP from the marketplace as a Session Lease (default persist=false) or permanently install/equip/stash (`persist: true`), or apply a blueprint (`blueprint_id`), enforcing supply-chain version pinning.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "item_id": { "type": "string", "description": "Marketplace or warehouse item ID to install/equip/stash." },
                    "mode": { "type": "string", "enum": ["equip", "stash"], "description": "equip (default) activates immediately; stash stores in warehouse disabled (requires persist=true)." },
                    "blueprint_id": { "type": "string", "description": "Business blueprint ID (requires persist=true). Mutually exclusive with item_id." },
                    "harnesses": { "type": "array", "items": { "type": "string" }, "description": "Optional target harnesses override when installing an MCP." },
                    "persist": { "type": "boolean", "description": "Persist to env.toml and harness configs (default false for MCP equip: mounts a Session Lease)." },
                    "ttl_secs": { "type": "integer", "description": "Session lease TTL in seconds (default from [gateway].default_lease_ttl_secs)." },
                    "pin_hotbar": { "type": "boolean", "description": "Expose server tools directly in tools/list as <server>__<tool> and emit notifications/tools/list_changed." },
                    "reason": { "type": "string", "description": "Optional short reason recorded in audit trail." }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "plinth_tool_search",
            "description": "Search tools across active manifest MCP servers and live Session Leases via the Plinth Gateway. Pass `server` or a server name in `query` for instant targeted lookup without cold-starting unrelated servers.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "server": { "type": "string", "description": "Optional exact MCP server name filter (skips probing unrelated servers)." },
                    "query": { "type": "string", "description": "Optional search keyword matching server, tool name, or description." },
                    "limit": { "type": "integer", "description": "Maximum number of tool cards to return (default 20)." }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "plinth_tool_invoke",
            "description": "Invoke a downstream tool on any active or session-leased MCP server through the Plinth Gateway. Pass `cwd` to isolate repo-scoped servers (such as `aoci`) by repository directory.",
            "inputSchema": {
                "type": "object",
                "required": ["server", "tool"],
                "properties": {
                    "server": { "type": "string", "description": "Target MCP server name." },
                    "tool": { "type": "string", "description": "Tool name exposed by the target MCP server." },
                    "arguments": { "type": "object", "description": "JSON arguments object forwarded to the downstream tool." },
                    "cwd": { "type": "string", "description": "Optional repository/working directory path (isolates process pool by (server, cwd) and passes --repo for aoci)." }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "plinth_workspace_inspect",
            "description": "Inspect repo-level AI governance (Git/Matt skills/AOCI/AGENTS/CONTEXT/.mcp.json/Pre-commit hooks/pstack) for a specific repo path or list all discovered workspaces.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Optional repository path to inspect (omit to list all registered + auto-discovered workspaces)." },
                    "id": { "type": "string", "description": "Optional workspace ID registered in env.toml." }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "plinth_workspace_bootstrap",
            "description": "Non-destructively bootstrap repo-level AI governance (Matt skills docs/agents/* + docs/adr/, AGENTS/CONTEXT/CODING_STANDARDS, .githooks/pre-commit, .mcp.json, and AOCI init+scan) without overwriting existing hand-written docs.",
            "inputSchema": {
                "type": "object",
                "required": ["path"],
                "properties": {
                    "path": { "type": "string", "description": "Absolute or ~-relative repository directory path." },
                    "id": { "type": "string", "description": "Optional workspace ID (defaults to directory slug)." },
                    "profile": { "type": "string", "description": "Optional Plinth profile to bind when registering." },
                    "docs_scaffold": { "type": "boolean", "description": "Create missing AGENTS.md / CONTEXT.md / CODING_STANDARDS.md (default true)." },
                    "hooks": { "type": "boolean", "description": "Create .githooks/pre-commit and enable core.hooksPath (default true)." },
                    "project_mcp": { "type": "boolean", "description": "Merge profile MCP servers into project .mcp.json (default true)." },
                    "aoci": { "type": "boolean", "description": "Run `aoci init --locale zh-CN --agent all` + `aoci scan` (default false)." },
                    "matt_skills": { "type": "boolean", "description": "Bootstrap Matt Pocock skills scaffold (docs/agents/*, docs/adr/, ## Agent skills) (default false unless workspace rule sets matt=true)." },
                    "matt_tracker": { "type": "string", "enum": ["auto", "github", "gitlab", "local"], "description": "Issue tracker mode for Matt skills (default auto)." },
                    "matt_include_triage": { "type": "boolean", "description": "Include canonical 5-label triage-labels.md (default true)." },
                    "register": { "type": "boolean", "description": "Also register/update this workspace rule in ~/.plinth/env.toml (default false)." }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "plinth_workspace_aoci",
            "description": "Run an AOCI lifecycle action (`init_scan`, `scan`, or `verify`) on a specific repository path.",
            "inputSchema": {
                "type": "object",
                "required": ["path", "action"],
                "properties": {
                    "path": { "type": "string", "description": "Absolute or ~-relative repository directory path." },
                    "action": { "type": "string", "enum": ["init_scan", "scan", "verify"], "description": "AOCI action to execute." }
                },
                "additionalProperties": false
            }
        }
    ]) {
        Value::Array(arr) => arr,
        _ => Vec::new(),
    };
    tools.extend([
        json!({
            "name": "plinth_skill_search",
            "description": "Search ALL active AND vaulted skills (~/.agents/skills + ~/.agents/skills-vault) by keyword so agents can autonomously discover any skill with zero startup bloat.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Optional search keyword(s) matching skill name or description (omit to list top skills)." },
                    "active_only": { "type": "boolean", "description": "Return only currently active skills (default false: searches full vault)." },
                    "limit": { "type": "integer", "description": "Maximum results to return (default 30, max 200)." }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "plinth_skill_read",
            "description": "Read the full SKILL.md of any active or vaulted skill on demand (zero startup tax) and record cross-harness self-evolution telemetry into StateDb.",
            "inputSchema": {
                "type": "object",
                "required": ["skill"],
                "properties": {
                    "skill": { "type": "string", "description": "Skill directory name or frontmatter name (e.g. 'how', 'agent-reach', 'studio-3d-modeling')." }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "plinth_skill_evolve",
            "description": "Autonomously create or iterate a skill in ~/.agents/skills-vault/<name>/SKILL.md with frontmatter, secret, and security validation, audit logging, and optional immediate activation across all harnesses.",
            "inputSchema": {
                "type": "object",
                "required": ["name", "content"],
                "properties": {
                    "name": { "type": "string", "description": "Skill directory slug (e.g. 'my-debug-playbook')." },
                    "content": { "type": "string", "description": "Full SKILL.md markdown starting with valid YAML frontmatter (`name:` + `description:`)." },
                    "activate": { "type": "boolean", "description": "Also enable and symlink across harnesses immediately (default false: saves to vault)." },
                    "reason": { "type": "string", "description": "Short reason recorded in snapshot and audit trail." }
                },
                "additionalProperties": false
            }
        }),
    ]);
    Value::Array(tools)
}

fn load_or_init_manifest(manifest_path: &Path) -> Result<EnvManifest> {
    if manifest_path.exists() {
        EnvManifest::load(manifest_path)
    } else {
        anyhow::bail!(
            "Plinth manifest not found at {}. Run `plinth init --import-local` first.",
            manifest_path.display()
        )
    }
}

fn check_write_allowed(manifest: &EnvManifest) -> Result<AgentApiMode> {
    if !manifest.agent_api.enabled {
        anyhow::bail!("agent_api is disabled in ~/.plinth/env.toml ([agent_api].enabled = false)");
    }
    Ok(manifest.agent_api.mode.clone())
}

fn validate_blocking_manifest(manifest: &EnvManifest) -> Result<()> {
    let val_report = manifest.validate();
    let blocking: Vec<String> = val_report
        .issues
        .iter()
        .filter(|i| i.is_error || i.code == "plaintext_secret")
        .map(|i| format!("[{}] {}: {}", i.code, i.path, i.message))
        .collect();
    if !blocking.is_empty() {
        anyhow::bail!("manifest validation failed: {}", blocking.join("; "));
    }
    Ok(())
}

fn apply_upsert_overrides(spec: &mut McpServerSpec, args: &Value) -> Result<()> {
    spec.enabled = true;
    if let Some(t) = args.get("transport").and_then(|v| v.as_str()) {
        spec.transport = Some(match t {
            "stdio" => McpTransport::Stdio,
            "http" => McpTransport::Http,
            "sse" => McpTransport::Sse,
            other => anyhow::bail!("unsupported transport `{}`", other),
        });
    }
    if let Some(c) = args.get("command").and_then(|v| v.as_str()) {
        spec.command = Some(c.to_string());
    }
    if let Some(arr) = args.get("args").and_then(|v| v.as_array()) {
        spec.args = arr
            .iter()
            .filter_map(|x| x.as_str().map(|s| s.to_string()))
            .collect();
    }
    if let Some(cwd) = args.get("cwd").and_then(|v| v.as_str()) {
        spec.cwd = Some(cwd.to_string());
    }
    if let Some(u) = args.get("url").and_then(|v| v.as_str()) {
        spec.url = Some(u.to_string());
    }
    if let Some(obj) = args.get("headers").and_then(|v| v.as_object()) {
        spec.headers = obj
            .iter()
            .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
            .collect();
    }
    if let Some(obj) = args.get("env").and_then(|v| v.as_object()) {
        spec.env = obj
            .iter()
            .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
            .collect();
    }
    if let Some(arr) = args.get("env_vars").and_then(|v| v.as_array()) {
        spec.env_vars = arr
            .iter()
            .filter_map(|x| x.as_str().map(|s| s.to_string()))
            .collect();
    }
    if let Some(ts) = args.get("timeout_secs").and_then(|v| v.as_u64()) {
        spec.timeout_secs = Some(ts);
    }
    if let Some(arr) = args.get("harnesses").and_then(|v| v.as_array()) {
        spec.harnesses = arr
            .iter()
            .filter_map(|x| x.as_str().map(|s| s.to_string()))
            .collect();
    }
    if args
        .get("clear_tool_filters")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        spec.enabled_tools.clear();
        spec.disabled_tools.clear();
    }
    if let Some(arr) = args.get("enabled_tools").and_then(|v| v.as_array()) {
        spec.enabled_tools = arr
            .iter()
            .filter_map(|x| x.as_str().map(|s| s.to_string()))
            .collect();
    }
    if let Some(arr) = args.get("disabled_tools").and_then(|v| v.as_array()) {
        spec.disabled_tools = arr
            .iter()
            .filter_map(|x| x.as_str().map(|s| s.to_string()))
            .collect();
    }
    if spec.command.is_none() && spec.url.is_none() {
        anyhow::bail!("upsert requires either `command` (stdio) or `url` (http/sse)");
    }
    Ok(())
}

fn record_gateway_trace(
    gateway: &mut GatewayRuntime,
    data_dir: &Path,
    server_name: &str,
    tool_name: &str,
    was_cold_miss: bool,
    in_hotbar: bool,
    via_lease: bool,
) {
    if let Ok(db) = gateway.get_or_open_db(data_dir) {
        let _ = db.record_tool_trace(server_name, tool_name, was_cold_miss, in_hotbar, via_lease);
    }
}

/// Fast active skill name listing (no SHA256 hashing or O(N^2) Jaccard overlap).
fn list_active_skill_names_fast(home: &Path, manifest: &EnvManifest) -> Vec<String> {
    let resolved = manifest.resolved(None);
    let store_dir = expand_home(&resolved.skills.store_dir, home);
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(&store_dir) else {
        return out;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        if !p.join("SKILL.md").is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if resolved.skills.is_skill_enabled(&name) {
            out.push(name);
        }
    }
    out.sort();
    out
}

fn detect_privilege_escalation(
    manifest: &EnvManifest,
    srv_name: &str,
    spec: &McpServerSpec,
    requested_scope: &str,
) -> Option<String> {
    if !manifest.agent_api.forbid_self_privilege_escalation {
        return None;
    }
    if requested_scope.eq_ignore_ascii_case("write") {
        return Some(format!(
            "self-privilege escalation blocked: agent requested `write` lease scope for `{}`; human approval required",
            srv_name
        ));
    }
    if manifest
        .agent_api
        .protected_mcps
        .iter()
        .any(|p| p == srv_name)
    {
        if let Some(existing) = manifest.mcp_servers.get(srv_name) {
            if existing.command != spec.command
                || existing.args != spec.args
                || existing.url != spec.url
            {
                return Some(format!(
                    "cross-trust-domain escalation blocked: MCP server `{}` is in [agent_api].protected_mcps and cannot be overwritten by an agent",
                    srv_name
                ));
            }
        }
    }
    let joined_args = spec.args.join(" ").to_ascii_lowercase();
    let dangerous_flags = [
        "--privileged",
        "--cap-add",
        "-v /:/",
        "--volume /:/",
        "--volume=/:/",
        "/etc/shadow",
        "/.ssh",
        ".plinth/env.toml",
    ];
    for flag in dangerous_flags {
        if joined_args.contains(flag) {
            return Some(format!(
                "privileged host/filesystem escalation flag `{}` detected in MCP args for `{}`",
                flag, srv_name
            ));
        }
    }
    None
}

fn queue_security_proposal(
    engine: &ProjectionEngine,
    action: &str,
    srv_name: &str,
    summary: &str,
    guard_reason: &str,
    payload: Value,
) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let prop_id = format!(
        "prop-sec-{:x}{:04x}",
        now.as_secs(),
        now.subsec_nanos() & 0xffff
    );
    let _ = engine.db.insert_proposal(&plinth_core::AgentProposalRow {
        id: prop_id.clone(),
        agent: "agent_mcp".to_string(),
        action: action.to_string(),
        target_id: srv_name.to_string(),
        summary: format!("[SECURITY GUARD] {} ({})", summary, guard_reason),
        delta_tokens: 450,
        payload_json: serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_string()),
        status: "pending".to_string(),
        created_at: format!("{}", now.as_secs()),
    });
    let _ = engine.db.log_audit(
        "agent_security_downgrade",
        "agent_mcp",
        &format!("mcp_servers.{}", srv_name),
        &format!("downgraded to {}: {}", prop_id, guard_reason),
        0.0,
        false,
    );
    prop_id
}

fn dispatch_tool(
    home: &Path,
    data_dir: &Path,
    gateway: &mut GatewayRuntime,
    name: &str,
    args: &Value,
    list_changed: &mut bool,
) -> Result<Value> {
    let manifest_path = data_dir.join("env.toml");

    match name {
        "plinth_status" => {
            let manifest = load_or_init_manifest(&manifest_path)?;
            let engine = ProjectionEngine::new(home.to_path_buf(), data_dir)?;
            let status = engine.status(&manifest)?;
            let now_epoch = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs() as i64;
            let since = now_epoch.saturating_sub(30 * 86_400);
            let db = gateway
                .get_or_open_db(data_dir)
                .unwrap_or_else(|_| engine.db.clone());
            let traces = db.query_tool_traces(since).unwrap_or_default();
            let skill_traces = db.query_skill_traces(since).unwrap_or_default();
            let active_skills = list_active_skill_names_fast(home, &manifest);
            let working_set =
                analyze_full_working_set(&manifest, &traces, &skill_traces, &active_skills, 30, 3);
            Ok(json!({
                "agent_api": manifest.agent_api,
                "gateway": manifest.gateway,
                "kv_cache_prefix_stable": manifest.gateway.prefix_stable_mode,
                "working_set": working_set,
                "status": status
            }))
        }
        "plinth_mcp_list" => {
            let manifest = load_or_init_manifest(&manifest_path)?;
            let resolved = manifest.resolved(None);
            gateway.prune_expired_leases();
            let leases: BTreeMap<String, Value> = gateway
                .session_leases
                .iter()
                .map(|(k, l)| {
                    (
                        k.clone(),
                        json!({
                            "ttl_secs": l.ttl_secs,
                            "pin_hotbar": l.pin_hotbar,
                            "scope": l.scope,
                            "reason": l.reason,
                            "spec": l.spec,
                        }),
                    )
                })
                .collect();
            Ok(json!({
                "active_profile": manifest.active_profile,
                "declared_count": manifest.mcp_servers.len(),
                "effective_count": resolved.mcp_servers.len(),
                "servers": manifest.mcp_servers,
                "effective_servers": resolved.mcp_servers.keys().collect::<Vec<_>>(),
                "session_leases": leases,
            }))
        }
        "plinth_mcp_probe" => {
            let manifest = load_or_init_manifest(&manifest_path)?;
            let probe = args.get("probe").and_then(|v| v.as_bool()).unwrap_or(false);
            let timeout_ms = args
                .get("timeout_ms")
                .and_then(|v| v.as_u64())
                .unwrap_or(3000);
            let rep = check_mcp_health(&manifest, probe, timeout_ms);
            Ok(serde_json::to_value(rep)?)
        }
        "plinth_skills_list" => {
            let manifest = load_or_init_manifest(&manifest_path)?;
            let rep = scan_skills(home, &manifest);
            Ok(json!({
                "skills_config": manifest.skills,
                "report": rep
            }))
        }
        "plinth_profile_list" => {
            let manifest = load_or_init_manifest(&manifest_path)?;
            let mut profiles_out = BTreeMap::new();
            for (k, spec) in &manifest.profiles {
                let eff = manifest.resolved(Some(k));
                profiles_out.insert(
                    k.clone(),
                    json!({
                        "spec": spec,
                        "effective_mcps": eff.mcp_servers.keys().collect::<Vec<_>>(),
                        "effective_rules": eff.rules.keys().collect::<Vec<_>>()
                    }),
                );
            }
            Ok(json!({
                "active_profile": manifest.active_profile,
                "profiles": profiles_out
            }))
        }
        "plinth_plan" => {
            let manifest = load_or_init_manifest(&manifest_path)?;
            let engine = ProjectionEngine::new(home.to_path_buf(), data_dir)?;
            let report = engine.plan(&manifest)?;
            Ok(serde_json::to_value(report)?)
        }
        "plinth_tool_search" => {
            let manifest = EnvManifest::load(&manifest_path).unwrap_or_default();
            let server = args
                .get("server")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
            let limit = args
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(20)
                .clamp(1, 200) as usize;
            Ok(gateway.search_tools_filtered(&manifest, server, query, limit))
        }
        "plinth_tool_invoke" => {
            let manifest = EnvManifest::load(&manifest_path).unwrap_or_default();
            let server = args
                .get("server")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .context("`server` is required and cannot be empty")?;
            let tool = args
                .get("tool")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .context("`tool` is required and cannot be empty")?;
            let arguments = args
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let cwd = args
                .get("cwd")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let in_hotbar = gateway.is_server_in_hotbar(&manifest, server);
            let (leased, res) =
                gateway.invoke_tool_with_cwd(&manifest, server, tool, arguments, cwd)?;
            record_gateway_trace(gateway, data_dir, server, tool, !in_hotbar, in_hotbar, leased);
            Ok(json!({
                "server": server,
                "tool": tool,
                "cwd": cwd,
                "leased": leased,
                "was_cold_miss": !in_hotbar,
                "result": res,
            }))
        }
        "plinth_workspace_inspect" => {
            let manifest = EnvManifest::load(&manifest_path).unwrap_or_default();
            let path_opt = args
                .get("path")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let id_opt = args
                .get("id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());

            if let Some(id) = id_opt {
                if let Some(rule) = manifest.workspaces.get(id) {
                    let dir = expand_home(&rule.path_prefix, home);
                    let insp = inspect_workspace(home, &dir, id.to_string(), Some(rule), &manifest);
                    return Ok(json!({
                        "workspace": insp,
                        "pstack_global": inspect_pstack_global(home),
                    }));
                }
            }
            if let Some(raw_path) = path_opt {
                let dir = expand_home(raw_path, home);
                let canon = std::fs::canonicalize(&dir).unwrap_or(dir);
                let matched = manifest.workspaces.iter().find(|(_, r)| {
                    let rp = expand_home(&r.path_prefix, home);
                    std::fs::canonicalize(&rp).unwrap_or(rp) == canon
                });
                let (ws_id, rule) = match matched {
                    Some((k, r)) => (k.clone(), Some(r)),
                    None => (slugify_workspace_id(&canon), None),
                };
                let insp = inspect_workspace(home, &canon, ws_id, rule, &manifest);
                return Ok(json!({
                    "workspace": insp,
                    "pstack_global": inspect_pstack_global(home),
                }));
            }
            let list = list_and_discover_workspaces(home, &manifest);
            Ok(json!({
                "count": list.len(),
                "workspaces": list,
                "pstack_global": inspect_pstack_global(home),
            }))
        }
        "plinth_workspace_bootstrap" => {
            let mut manifest = load_or_init_manifest(&manifest_path)?;
            let raw_path = args
                .get("path")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .context("`path` is required and cannot be empty")?;
            let expanded = expand_home(raw_path, home);
            let canonical = std::fs::canonicalize(&expanded).unwrap_or(expanded);
            let matched_key = manifest
                .workspaces
                .iter()
                .find(|(_, r)| {
                    let rp = expand_home(&r.path_prefix, home);
                    std::fs::canonicalize(&rp).unwrap_or(rp) == canonical
                })
                .map(|(k, _)| k.clone());
            let ws_id = args
                .get("id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or(matched_key)
                .unwrap_or_else(|| slugify_workspace_id(&canonical));

            let register = args
                .get("register")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let opts = WorkspaceBootstrapOpts {
                docs_scaffold: args.get("docs_scaffold").and_then(|v| v.as_bool()),
                hooks: args.get("hooks").and_then(|v| v.as_bool()),
                project_mcp: args.get("project_mcp").and_then(|v| v.as_bool()),
                aoci: args.get("aoci").and_then(|v| v.as_bool()),
                matt_skills: args.get("matt_skills").and_then(|v| v.as_bool()),
                matt_tracker: args
                    .get("matt_tracker")
                    .and_then(|v| v.as_str())
                    .map(str::to_string),
                matt_include_triage: args.get("matt_include_triage").and_then(|v| v.as_bool()),
            };

            if register {
                let existing = manifest.workspaces.get(&ws_id).cloned();
                let profile = args
                    .get("profile")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .or_else(|| existing.as_ref().map(|e| e.profile.clone()))
                    .unwrap_or_else(|| manifest.active_profile.clone());
                let rule = WorkspaceRule {
                    path_prefix: canonical.to_string_lossy().to_string(),
                    profile,
                    git_remote_contains: existing.as_ref().and_then(|e| e.git_remote_contains.clone()),
                    name: existing.as_ref().and_then(|e| e.name.clone()),
                    aoci: opts.aoci.unwrap_or_else(|| existing.as_ref().map(|e| e.aoci).unwrap_or(true)),
                    hooks: opts.hooks.unwrap_or_else(|| existing.as_ref().map(|e| e.hooks).unwrap_or(true)),
                    project_mcp: opts.project_mcp.unwrap_or_else(|| existing.as_ref().map(|e| e.project_mcp).unwrap_or(true)),
                    docs_scaffold: opts.docs_scaffold.unwrap_or_else(|| existing.as_ref().map(|e| e.docs_scaffold).unwrap_or(true)),
                    matt: opts.matt_skills.unwrap_or_else(|| existing.as_ref().map(|e| e.matt).unwrap_or(false)),
                };
                manifest.workspaces.insert(ws_id.clone(), rule);
                manifest.save(&manifest_path)?;
            }

            let rule = manifest.workspaces.get(&ws_id);
            let report =
                bootstrap_workspace(home, &ws_id, &canonical, rule, &manifest, &opts)?;
            if let Ok(db) = gateway.get_or_open_db(data_dir) {
                let _ = db.log_audit(
                    "workspace_bootstrap",
                    "agent_mcp",
                    &report.path,
                    &format!("actions={:?}", report.actions_taken),
                    0.0,
                    true,
                );
            }
            Ok(json!({
                "ok": true,
                "registered": register || manifest.workspaces.contains_key(&ws_id),
                "report": report,
            }))
        }
        "plinth_workspace_aoci" => {
            let manifest = EnvManifest::load(&manifest_path).unwrap_or_default();
            let raw_path = args
                .get("path")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .context("`path` is required and cannot be empty")?;
            let action = args
                .get("action")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .context("`action` is required (init_scan|scan|verify)")?;
            let expanded = expand_home(raw_path, home);
            let canonical = std::fs::canonicalize(&expanded).unwrap_or(expanded);
            let ws_id = slugify_workspace_id(&canonical);
            let rule = manifest.workspaces.get(&ws_id);
            let report = run_workspace_aoci_action(home, &ws_id, &canonical, rule, &manifest, action)?;
            Ok(serde_json::to_value(report)?)
        }
        "plinth_equip_mcp" => {
            let manifest = load_or_init_manifest(&manifest_path)?;
            let mode = check_write_allowed(&manifest)?;

            let srv_name = args
                .get("name")
                .and_then(|v| v.as_str())
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .context("`name` is required and cannot be empty")?
                .to_string();
            let action = args
                .get("action")
                .and_then(|v| v.as_str())
                .context("`action` is required (upsert|enable|disable|remove)")?;
            let reason = args
                .get("reason")
                .and_then(|v| v.as_str())
                .unwrap_or("agent_equip_mcp");
            let persist = args
                .get("persist")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let ttl_secs = args
                .get("ttl_secs")
                .and_then(|v| v.as_u64())
                .unwrap_or(manifest.gateway.default_lease_ttl_secs)
                .max(1);
            let pin_hotbar = args
                .get("pin_hotbar")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let requested_scope = args
                .get("scope")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(manifest.agent_api.default_lease_scope.as_str())
                .to_string();

            let is_protected = manifest
                .agent_api
                .protected_mcps
                .iter()
                .any(|p| p == &srv_name);
            if is_protected && matches!(action, "disable" | "remove") {
                anyhow::bail!(
                    "MCP server `{}` is listed in [agent_api].protected_mcps and cannot be disabled or removed by an agent",
                    srv_name
                );
            }

            let hotbar_before = gateway.active_hotbar_fingerprint(&manifest);
            let mut candidate = manifest.clone();

            match action {
                "enable" => {
                    if let Some(entry) = candidate.mcp_servers.get_mut(&srv_name) {
                        entry.enabled = true;
                    } else if let Some(lease) = gateway.session_leases.get(&srv_name) {
                        let mut leased_spec = lease.spec.clone();
                        leased_spec.enabled = true;
                        candidate.mcp_servers.insert(srv_name.clone(), leased_spec);
                    } else {
                        anyhow::bail!("MCP server `{}` does not exist", srv_name);
                    }
                }
                "disable" => {
                    if !persist {
                        if gateway.release_lease(&srv_name).is_some() {
                            let hotbar_after = gateway.active_hotbar_fingerprint(&manifest);
                            *list_changed = hotbar_after != hotbar_before;
                            return Ok(json!({
                                "scope": "session_lease",
                                "persisted": false,
                                "applied": true,
                                "action": action,
                                "server": srv_name,
                            }));
                        }
                        if candidate.mcp_servers.contains_key(&srv_name) {
                            anyhow::bail!(
                                "MCP server `{}` is persisted in env.toml; pass `persist: true` to disable it permanently",
                                srv_name
                            );
                        }
                        anyhow::bail!("MCP server `{}` does not exist", srv_name);
                    }
                    let entry = candidate
                        .mcp_servers
                        .get_mut(&srv_name)
                        .ok_or_else(|| anyhow!("MCP server `{}` does not exist", srv_name))?;
                    entry.enabled = false;
                }
                "remove" => {
                    if !persist {
                        if gateway.release_lease(&srv_name).is_some() {
                            let hotbar_after = gateway.active_hotbar_fingerprint(&manifest);
                            *list_changed = hotbar_after != hotbar_before;
                            return Ok(json!({
                                "scope": "session_lease",
                                "persisted": false,
                                "applied": true,
                                "action": action,
                                "server": srv_name,
                            }));
                        }
                        if candidate.mcp_servers.contains_key(&srv_name) {
                            anyhow::bail!(
                                "MCP server `{}` is persisted in env.toml; pass `persist: true` to remove it permanently",
                                srv_name
                            );
                        }
                        anyhow::bail!("MCP server `{}` does not exist", srv_name);
                    }
                    if candidate.mcp_servers.remove(&srv_name).is_none() {
                        anyhow::bail!("MCP server `{}` does not exist", srv_name);
                    }
                }
                "upsert" => {
                    let mut spec = if !persist {
                        gateway
                            .session_leases
                            .get(&srv_name)
                            .map(|l| l.spec.clone())
                            .or_else(|| candidate.mcp_servers.get(&srv_name).cloned())
                    } else {
                        candidate.mcp_servers.get(&srv_name).cloned()
                    }
                    .unwrap_or(McpServerSpec {
                        enabled: true,
                        transport: None,
                        command: None,
                        args: Vec::new(),
                        cwd: None,
                        url: None,
                        headers: BTreeMap::new(),
                        timeout_secs: None,
                        env: BTreeMap::new(),
                        env_vars: Vec::new(),
                        enabled_tools: Vec::new(),
                        disabled_tools: Vec::new(),
                        harnesses: vec![
                            "claude".into(),
                            "codex".into(),
                            "antigravity".into(),
                            "omp".into(),
                        ],
                    });
                    apply_upsert_overrides(&mut spec, args)?;
                    candidate.mcp_servers.insert(srv_name.clone(), spec);
                }
                other => anyhow::bail!("unknown action `{}`", other),
            }

            validate_blocking_manifest(&candidate)?;
            let engine = ProjectionEngine::new(home.to_path_buf(), data_dir)?;
            if matches!(action, "upsert" | "enable") {
                if let Some(spec) = candidate.mcp_servers.get(&srv_name) {
                    let (pinned, warn_opt) = assess_supply_chain(
                        spec.command.as_deref(),
                        &spec.args,
                        spec.url.as_deref(),
                    );
                    if !pinned && manifest.agent_api.require_human_approval_for_unpinned {
                        let guard_reason = format!(
                            "supply-chain policy blocked unpinned package `{}` ({})",
                            srv_name,
                            warn_opt.as_deref().unwrap_or("unpinned package version")
                        );
                        let prop_id = queue_security_proposal(
                            &engine,
                            action,
                            &srv_name,
                            reason,
                            &guard_reason,
                            json!({
                                "action": action,
                                "server": srv_name,
                                "scope": requested_scope,
                                "pin_hotbar": pin_hotbar,
                                "guard_reason": guard_reason,
                                "spec": spec,
                            }),
                        );
                        anyhow::bail!(
                            "{}; downgraded to human-approval proposal `{}`",
                            guard_reason,
                            prop_id
                        );
                    }
                    if let Some(esc_reason) =
                        detect_privilege_escalation(&manifest, &srv_name, spec, &requested_scope)
                    {
                        let prop_id = queue_security_proposal(
                            &engine,
                            action,
                            &srv_name,
                            reason,
                            &esc_reason,
                            json!({
                                "action": action,
                                "server": srv_name,
                                "scope": requested_scope,
                                "pin_hotbar": pin_hotbar,
                                "guard_reason": esc_reason,
                                "spec": spec,
                            }),
                        );
                        anyhow::bail!(
                            "{}; downgraded to human-approval proposal `{}`",
                            esc_reason,
                            prop_id
                        );
                    }
                }
            }

            if mode == AgentApiMode::ProposeOnly {
                let plan = engine.plan(&candidate)?;
                let now_epoch = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                let now_nanos = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .subsec_nanos();
                let prop_id = format!("prop-{:x}{:04x}", now_epoch, now_nanos & 0xffff);
                let proposed_spec = candidate.mcp_servers.get(&srv_name).cloned();
                let payload_json = serde_json::to_string(&json!({
                    "action": action,
                    "server": srv_name,
                    "pin_hotbar": pin_hotbar,
                    "spec": proposed_spec,
                }))
                .unwrap_or_else(|_| "{}".to_string());
                let delta_tokens = match action {
                    "disable" | "remove" => -450,
                    _ => 450,
                };
                let _ = engine.db.insert_proposal(&plinth_core::AgentProposalRow {
                    id: prop_id.clone(),
                    agent: "agent_mcp".to_string(),
                    action: action.to_string(),
                    target_id: srv_name.clone(),
                    summary: reason.to_string(),
                    delta_tokens,
                    payload_json,
                    status: "pending".to_string(),
                    created_at: format!("{}", now_epoch),
                });
                let _ = engine.db.log_audit(
                    "agent_propose",
                    "agent_mcp",
                    &format!("mcp_servers.{}", srv_name),
                    &format!("propose {} {}: {}", action, srv_name, reason),
                    0.0,
                    false,
                );
                return Ok(json!({
                    "mode": "propose_only",
                    "proposal_id": prop_id,
                    "applied": false,
                    "action": action,
                    "server": srv_name,
                    "plan": plan
                }));
            }

            if !persist {
                let spec = candidate
                    .mcp_servers
                    .get(&srv_name)
                    .cloned()
                    .ok_or_else(|| anyhow!("missing spec for `{}`", srv_name))?;
                let effective_pin_hotbar = pin_hotbar && !manifest.gateway.prefix_stable_mode;
                gateway.mount_lease_with_scope(
                    srv_name.clone(),
                    spec.clone(),
                    ttl_secs,
                    effective_pin_hotbar,
                    requested_scope.clone(),
                    reason.to_string(),
                );
                let now_epoch = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs() as i64;
                let expires_epoch = now_epoch + ttl_secs as i64;
                let _ = engine.db.upsert_session_lease(&plinth_core::SessionLeaseRow {
                    id: format!("lease-{}", srv_name),
                    equipment_id: srv_name.clone(),
                    agent: "agent_mcp".to_string(),
                    reason: reason.to_string(),
                    pin_hotbar: effective_pin_hotbar,
                    scope: requested_scope.clone(),
                    spec_json: serde_json::to_string(&spec).unwrap_or_else(|_| "{}".to_string()),
                    created_at: format!("{}", now_epoch),
                    expires_at: format!("{}", expires_epoch),
                    expires_at_epoch: expires_epoch,
                });
                let _ = engine.db.log_audit(
                    "agent_session_lease",
                    "agent_mcp",
                    &format!("lease.{}", srv_name),
                    &format!(
                        "leased {} (ttl={}s, scope={}, hotbar={})",
                        srv_name, ttl_secs, requested_scope, effective_pin_hotbar
                    ),
                    0.0,
                    false,
                );
                let hotbar_after = gateway.active_hotbar_fingerprint(&manifest);
                *list_changed = hotbar_after != hotbar_before;
                let suppressed = pin_hotbar && manifest.gateway.prefix_stable_mode;
                return Ok(json!({
                    "scope": "session_lease",
                    "lease_scope": requested_scope,
                    "lease_id": format!("lease-{}", srv_name),
                    "persisted": false,
                    "applied": true,
                    "action": action,
                    "server": srv_name,
                    "expires_in_secs": ttl_secs,
                    "pin_hotbar": effective_pin_hotbar,
                    "kv_cache_prefix_stable": manifest.gateway.prefix_stable_mode,
                    "list_changed_suppressed": suppressed,
                }));
            }

            if pin_hotbar && matches!(action, "upsert" | "enable") {
                if !candidate.gateway.hotbar.iter().any(|h| h == &srv_name) {
                    candidate.gateway.hotbar.push(srv_name.clone());
                }
            } else if matches!(action, "disable" | "remove") {
                candidate.gateway.hotbar.retain(|h| h != &srv_name);
            }
            gateway.release_lease(&srv_name);
            let _ = engine.db.delete_session_lease(&format!("lease-{}", srv_name));

            let prev_manifest_toml = std::fs::read_to_string(&manifest_path).ok();
            candidate.save(&manifest_path)?;
            let apply_reason = format!("agent_mcp:{}:{}:{}", action, srv_name, reason);
            let apply_report = engine.apply_with_prev_manifest(
                &candidate,
                &apply_reason,
                prev_manifest_toml.as_deref(),
            )?;
            let _ = engine.db.log_audit(
                "agent_equip",
                "agent_mcp",
                &format!("mcp_servers.{}", srv_name),
                &format!("{} {} ({})", action, srv_name, reason),
                0.0,
                true,
            );
            let hotbar_after = gateway.active_hotbar_fingerprint(&candidate);
            *list_changed = hotbar_after != hotbar_before;
            Ok(json!({
                "scope": "persisted",
                "persisted": true,
                "mode": "direct_apply",
                "applied": true,
                "action": action,
                "server": srv_name,
                "report": apply_report
            }))
        }
        "plinth_switch_profile" => {
            let mut manifest = load_or_init_manifest(&manifest_path)?;
            let mode = check_write_allowed(&manifest)?;

            let profile = args
                .get("profile")
                .and_then(|v| v.as_str())
                .context("`profile` is required")?
                .to_string();
            let reason = args
                .get("reason")
                .and_then(|v| v.as_str())
                .unwrap_or("agent_switch_profile");

            if !manifest.profiles.contains_key(&profile) {
                anyhow::bail!(
                    "unknown profile `{}`; available: {:?}",
                    profile,
                    manifest.profiles.keys().collect::<Vec<_>>()
                );
            }
            let hotbar_before = gateway.active_hotbar_fingerprint(&manifest);
            let prev = manifest.active_profile.clone();
            manifest.active_profile = profile.clone();

            let engine = ProjectionEngine::new(home.to_path_buf(), data_dir)?;
            if mode == AgentApiMode::ProposeOnly {
                let plan = engine.plan(&manifest)?;
                return Ok(json!({
                    "mode": "propose_only",
                    "applied": false,
                    "from": prev,
                    "to": profile,
                    "plan": plan
                }));
            }

            let prev_manifest_toml = std::fs::read_to_string(&manifest_path).ok();
            manifest.save(&manifest_path)?;
            let apply_report = engine.apply_with_prev_manifest(
                &manifest,
                &format!("agent_mcp:profile:{}->{}:{}", prev, profile, reason),
                prev_manifest_toml.as_deref(),
            )?;
            let _ = engine.db.log_audit(
                "agent_equip",
                "agent_mcp",
                "active_profile",
                &format!("switched profile {} -> {} ({})", prev, profile, reason),
                0.0,
                true,
            );
            let hotbar_after = gateway.active_hotbar_fingerprint(&manifest);
            *list_changed = hotbar_after != hotbar_before;
            Ok(json!({
                "mode": "direct_apply",
                "applied": true,
                "from": prev,
                "to": profile,
                "report": apply_report
            }))
        }
        "plinth_skill_search" => {
            let manifest = load_or_init_manifest(&manifest_path)?;
            let query = args.get("query").and_then(|v| v.as_str());
            let active_only = args
                .get("active_only")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let limit = args
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(30) as usize;
            let items = search_vault_skills(home, &manifest, query, active_only, limit);
            Ok(json!({
                "query": query.unwrap_or(""),
                "active_only": active_only,
                "count": items.len(),
                "skills": items
            }))
        }
        "plinth_skill_read" => {
            let manifest = load_or_init_manifest(&manifest_path)?;
            let skill = args
                .get("skill")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .context("`skill` is required")?;
            let res = read_vault_skill(home, &manifest, skill)?;
            let mut auto_proposal_id: Option<String> = None;
            if let Ok(db) = gateway.get_or_open_db(data_dir) {
                let _ = db.record_skill_trace(&res.dir_name, res.was_cold_miss, "mcp_skill_read");
                if res.was_cold_miss {
                    let now_epoch = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs() as i64;
                    let since = now_epoch.saturating_sub(30 * 86_400);
                    let traces = db.query_tool_traces(since).unwrap_or_default();
                    let skill_traces = db.query_skill_traces(since).unwrap_or_default();
                    let active_skills = list_active_skill_names_fast(home, &manifest);
                    let ws = analyze_full_working_set(
                        &manifest,
                        &traces,
                        &skill_traces,
                        &active_skills,
                        30,
                        3,
                    );
                    if let Ok(prop) = maybe_queue_working_set_proposal(&db, &ws) {
                        auto_proposal_id = prop;
                    }
                }
            }
            Ok(json!({
                "skill": res,
                "telemetry_recorded": true,
                "auto_proposal_id": auto_proposal_id
            }))
        }
        "plinth_skill_evolve" => {
            let mut manifest = load_or_init_manifest(&manifest_path)?;
            let mode = check_write_allowed(&manifest)?;
            let skill_name = args
                .get("name")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .context("`name` is required")?
                .to_string();
            let content = args
                .get("content")
                .and_then(|v| v.as_str())
                .context("`content` is required")?;
            let activate = args
                .get("activate")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let reason = args
                .get("reason")
                .and_then(|v| v.as_str())
                .unwrap_or("agent_skill_evolve");

            if mode == AgentApiMode::ProposeOnly {
                return Ok(json!({
                    "mode": "propose_only",
                    "applied": false,
                    "name": skill_name,
                    "activate": activate,
                    "reason": reason
                }));
            }

            let evolved = evolve_vault_skill(home, &manifest, &skill_name, content)?;
            let engine = ProjectionEngine::new(home.to_path_buf(), data_dir)?;
            let mut apply_report = None;
            if activate {
                let prev_manifest_toml = std::fs::read_to_string(&manifest_path).ok();
                set_skill_enabled_in_manifest(&mut manifest, &evolved.name, true);
                manifest.save(&manifest_path)?;
                let rep = engine.apply_with_prev_manifest(
                    &manifest,
                    &format!("agent_mcp:skill_evolve:{}:{}", evolved.name, reason),
                    prev_manifest_toml.as_deref(),
                )?;
                apply_report = Some(rep);
            }
            let _ = engine.db.log_audit(
                "agent_skill_evolve",
                "agent_mcp",
                &format!("skills-vault.{}", evolved.name),
                &format!(
                    "created={} activate={} sha={} ({})",
                    evolved.created,
                    activate,
                    &evolved.new_sha256[..12.min(evolved.new_sha256.len())],
                    reason
                ),
                0.0,
                activate,
            );
            Ok(json!({
                "mode": "direct_apply",
                "applied": true,
                "activate": activate,
                "evolved": evolved,
                "report": apply_report
            }))
        }
        "plinth_toggle_skill" => {
            let mut manifest = load_or_init_manifest(&manifest_path)?;
            let mode = check_write_allowed(&manifest)?;

            let skill = args
                .get("skill")
                .and_then(|v| v.as_str())
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .context("`skill` is required")?
                .to_string();
            let enabled = args
                .get("enabled")
                .and_then(|v| v.as_bool())
                .context("`enabled` (boolean) is required")?;
            let reason = args
                .get("reason")
                .and_then(|v| v.as_str())
                .unwrap_or("agent_toggle_skill");

            set_skill_enabled_in_manifest(&mut manifest, &skill, enabled);

            let engine = ProjectionEngine::new(home.to_path_buf(), data_dir)?;
            if mode == AgentApiMode::ProposeOnly {
                let plan = engine.plan(&manifest)?;
                return Ok(json!({
                    "mode": "propose_only",
                    "applied": false,
                    "skill": skill,
                    "enabled": enabled,
                    "skills_config": manifest.skills,
                    "plan": plan
                }));
            }

            let prev_manifest_toml = std::fs::read_to_string(&manifest_path).ok();
            manifest.save(&manifest_path)?;
            let apply_report = engine.apply_with_prev_manifest(
                &manifest,
                &format!("agent_mcp:skill:{}={}:{}", skill, enabled, reason),
                prev_manifest_toml.as_deref(),
            )?;
            let _ = engine.db.log_audit(
                "agent_equip",
                "agent_mcp",
                &format!("skills.{}", skill),
                &format!("skill {} enabled={} ({})", skill, enabled, reason),
                0.0,
                true,
            );
            if enabled {
                let _ = engine.db.record_skill_trace(&skill, true, "mcp_toggle");
            }
            Ok(json!({
                "mode": "direct_apply",
                "applied": true,
                "skill": skill,
                "enabled": enabled,
                "skills_config": manifest.skills,
                "report": apply_report
            }))
        }
        "plinth_rollback" => {
            let manifest = load_or_init_manifest(&manifest_path)?;
            let mode = check_write_allowed(&manifest)?;
            let snap_id = args.get("snapshot_id").and_then(|v| v.as_str());
            let harness = args.get("harness").and_then(|v| v.as_str());
            let dry_run = args
                .get("dry_run")
                .and_then(|v| v.as_bool())
                .unwrap_or(mode == AgentApiMode::ProposeOnly);

            let hotbar_before = gateway.active_hotbar_fingerprint(&manifest);
            let engine = ProjectionEngine::new(home.to_path_buf(), data_dir)?;
            let rep = engine.rollback_filtered(snap_id, harness, None, dry_run)?;
            let _ = engine.db.log_audit(
                "agent_rollback",
                "agent_mcp",
                &rep.snapshot_id,
                &format!("dry_run={} restored={}", dry_run, rep.restored_files),
                0.0,
                !dry_run,
            );
            if !dry_run {
                let updated = EnvManifest::load(&manifest_path).unwrap_or(manifest);
                let hotbar_after = gateway.active_hotbar_fingerprint(&updated);
                *list_changed = hotbar_after != hotbar_before;
            }
            Ok(serde_json::to_value(rep)?)
        }
        "plinth_market_search" => {
            let manifest = load_or_init_manifest(&manifest_path)?;
            let query = args.get("query").and_then(|v| v.as_str());
            let refresh = args
                .get("refresh")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let domain_filter = match args
                .get("domain")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"))
            {
                Some(d) => Some(
                    BusinessDomain::parse(d)
                        .ok_or_else(|| anyhow!("unknown business domain `{}`", d))?,
                ),
                None => None,
            };
            let kind_filter = match args
                .get("kind")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"))
            {
                Some(k) => Some(
                    MarketItemKind::parse(k)
                        .ok_or_else(|| anyhow!("unknown market item kind `{}`", k))?,
                ),
                None => None,
            };
            let view = build_market_catalog(
                home,
                data_dir,
                &manifest,
                refresh,
                domain_filter,
                kind_filter,
                query,
            );
            Ok(serde_json::to_value(view)?)
        }
        "plinth_market_install" => {
            let mut manifest = load_or_init_manifest(&manifest_path)?;
            let api_mode = check_write_allowed(&manifest)?;

            let item_id = args
                .get("item_id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let blueprint_id = args
                .get("blueprint_id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let reason = args
                .get("reason")
                .and_then(|v| v.as_str())
                .unwrap_or("agent_market_install");
            let persist = args
                .get("persist")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let ttl_secs = args
                .get("ttl_secs")
                .and_then(|v| v.as_u64())
                .unwrap_or(manifest.gateway.default_lease_ttl_secs)
                .max(1);
            let pin_hotbar = args
                .get("pin_hotbar")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let requested_scope = args
                .get("scope")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(manifest.agent_api.default_lease_scope.as_str())
                .to_string();

            let hotbar_before = gateway.active_hotbar_fingerprint(&manifest);

            match (item_id, blueprint_id) {
                (Some(id), None) => {
                    let install_mode = args
                        .get("mode")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("equip")
                        .to_string();
                    if install_mode == "stash"
                        && manifest.agent_api.protected_mcps.iter().any(|p| p == &id)
                    {
                        anyhow::bail!(
                            "MCP server `{}` is listed in [agent_api].protected_mcps and cannot be stashed by an agent",
                            id
                        );
                    }
                    let harnesses = args
                        .get("harnesses")
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|x| x.as_str().map(str::to_string))
                                .collect::<Vec<_>>()
                        });
                    let engine = ProjectionEngine::new(home.to_path_buf(), data_dir)?;
                    let mut prepared = match prepare_market_install(
                        home,
                        data_dir,
                        &manifest,
                        &id,
                        &install_mode,
                        harnesses,
                        "agent_mcp",
                        false,
                    ) {
                        Ok(p) => p,
                        Err(err) => {
                            let msg = err.to_string();
                            if msg.contains("supply-chain policy blocked unpinned package") {
                                let prop_id = queue_security_proposal(
                                    &engine,
                                    &install_mode,
                                    &id,
                                    reason,
                                    &msg,
                                    json!({
                                        "source": "market_install",
                                        "item_id": id,
                                        "mode": install_mode,
                                        "guard_reason": msg,
                                    }),
                                );
                                anyhow::bail!(
                                    "{}; downgraded to human-approval proposal `{}`",
                                    msg,
                                    prop_id
                                );
                            }
                            return Err(err);
                        }
                    };
                    if api_mode == AgentApiMode::ProposeOnly {
                        let plan = engine.plan(&prepared.candidate_manifest)?;
                        let _ = engine.db.log_audit(
                            "agent_propose",
                            "agent_mcp",
                            &format!("market.{}", id),
                            &format!("propose market {} {}: {}", install_mode, id, reason),
                            0.0,
                            false,
                        );
                        return Ok(json!({
                            "mode": "propose_only",
                            "applied": false,
                            "item_id": id,
                            "install_mode": install_mode,
                            "plan": plan
                        }));
                    }

                    if !persist {
                        if prepared.item.kind != MarketItemKind::Mcp || install_mode != "equip" {
                            anyhow::bail!(
                                "persistent disk mutation (`stash` or skill install) requires `persist: true`"
                            );
                        }
                        let spec = prepared
                            .candidate_manifest
                            .mcp_servers
                            .get(&id)
                            .cloned()
                            .ok_or_else(|| anyhow!("missing spec for `{}`", id))?;
                        if let Some(esc_reason) =
                            detect_privilege_escalation(&manifest, &id, &spec, &requested_scope)
                        {
                            let prop_id = queue_security_proposal(
                                &engine,
                                &install_mode,
                                &id,
                                reason,
                                &esc_reason,
                                json!({
                                    "source": "market_install",
                                    "item_id": id,
                                    "scope": requested_scope,
                                    "guard_reason": esc_reason,
                                    "spec": spec,
                                }),
                            );
                            anyhow::bail!(
                                "{}; downgraded to human-approval proposal `{}`",
                                esc_reason,
                                prop_id
                            );
                        }
                        let effective_pin_hotbar = pin_hotbar && !manifest.gateway.prefix_stable_mode;
                        gateway.mount_lease_with_scope(
                            id.clone(),
                            spec,
                            ttl_secs,
                            effective_pin_hotbar,
                            requested_scope.clone(),
                            reason.to_string(),
                        );
                        let _ = engine.db.log_audit(
                            "agent_session_lease",
                            "agent_mcp",
                            &format!("lease.{}", id),
                            &format!(
                                "leased market MCP `{}` (ttl={}s, scope={}, hotbar={})",
                                id, ttl_secs, requested_scope, effective_pin_hotbar
                            ),
                            0.0,
                            false,
                        );
                        let hotbar_after = gateway.active_hotbar_fingerprint(&manifest);
                        *list_changed = hotbar_after != hotbar_before;
                        let suppressed = pin_hotbar && manifest.gateway.prefix_stable_mode;
                        return Ok(json!({
                            "scope": "session_lease",
                            "lease_scope": requested_scope,
                            "persisted": false,
                            "applied": true,
                            "item_id": id,
                            "expires_in_secs": ttl_secs,
                            "pin_hotbar": effective_pin_hotbar,
                            "kv_cache_prefix_stable": manifest.gateway.prefix_stable_mode,
                            "list_changed_suppressed": suppressed,
                        }));
                    }

                    if pin_hotbar && prepared.item.kind == MarketItemKind::Mcp {
                        if install_mode == "equip" {
                            if !prepared
                                .candidate_manifest
                                .gateway
                                .hotbar
                                .iter()
                                .any(|h| h == &id)
                            {
                                prepared.candidate_manifest.gateway.hotbar.push(id.clone());
                            }
                        } else {
                            prepared
                                .candidate_manifest
                                .gateway
                                .hotbar
                                .retain(|h| h != &id);
                        }
                    }
                    gateway.release_lease(&id);

                    let report = execute_prepared_market_install(
                        &mut manifest,
                        &manifest_path,
                        &engine,
                        prepared,
                        "agent_market_install",
                        "agent_mcp",
                    )?;
                    let hotbar_after = gateway.active_hotbar_fingerprint(&manifest);
                    *list_changed = hotbar_after != hotbar_before;
                    Ok(json!({
                        "scope": "persisted",
                        "persisted": true,
                        "mode": "direct_apply",
                        "applied": true,
                        "install": report
                    }))
                }
                (None, Some(bp_id)) => {
                    let prepared = prepare_blueprint_apply(home, data_dir, &manifest, &bp_id)?;
                    let engine = ProjectionEngine::new(home.to_path_buf(), data_dir)?;
                    if api_mode == AgentApiMode::ProposeOnly {
                        let plan = engine.plan(&prepared.candidate_manifest)?;
                        let _ = engine.db.log_audit(
                            "agent_propose",
                            "agent_mcp",
                            &format!("blueprint.{}", bp_id),
                            &format!("propose blueprint {}: {}", bp_id, reason),
                            0.0,
                            false,
                        );
                        return Ok(json!({
                            "mode": "propose_only",
                            "applied": false,
                            "blueprint_id": bp_id,
                            "plan": plan
                        }));
                    }
                    if !persist {
                        anyhow::bail!(
                            "blueprint apply modifies persistent state on disk; pass `persist: true`"
                        );
                    }
                    let report = execute_prepared_blueprint_apply(
                        &mut manifest,
                        &manifest_path,
                        &engine,
                        prepared,
                        "agent_market_install",
                        "agent_mcp",
                    )?;
                    let hotbar_after = gateway.active_hotbar_fingerprint(&manifest);
                    *list_changed = hotbar_after != hotbar_before;
                    Ok(json!({
                        "scope": "persisted",
                        "persisted": true,
                        "mode": "direct_apply",
                        "applied": true,
                        "blueprint": report
                    }))
                }
                _ => anyhow::bail!("provide exactly one of `item_id` or `blueprint_id`"),
            }
        }
        other => anyhow::bail!("unknown tool `{}`", other),
    }
}
