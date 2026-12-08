pub mod loadout;
pub mod v1;

use anyhow::Result;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{header, HeaderMap, HeaderName, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use loadout::{build_loadout_view, unseal_mcp_spec};
use rust_embed::Embed;
use serde::Deserialize;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use plinth_adapters::{
    apply_business_blueprint, build_market_catalog, install_market_item,
    validate_market_source_spec, BusinessDomain, MarketItemKind, ProjectionEngine,
};
use plinth_core::{AuditEvent, CasStore, EnvManifest, MarketSourceSpec};
use plinth_guard::{GuardEvent, GuardHandle};
use tower_http::cors::{AllowOrigin, CorsLayer};
use tracing::info;

#[derive(Embed)]
#[folder = "../../web/dist"]
struct WebAssets;

pub struct AppState {
    pub engine: Arc<ProjectionEngine>,
    pub manifest_path: PathBuf,
    pub manifest: Mutex<EnvManifest>,
    pub guard: GuardHandle,
}

#[derive(Deserialize)]
struct RollbackReq {
    snapshot_id: Option<String>,
    harness: Option<String>,
    dry_run: Option<bool>,
}

#[derive(Deserialize)]
struct PauseReq {
    duration_secs: Option<u64>,
}

#[derive(Deserialize)]
struct ManifestTomlReq {
    toml: String,
}

#[derive(Deserialize, Default)]
struct LoadoutQuery {
    #[serde(default)]
    probe: bool,
}

#[derive(Deserialize)]
struct SkillToggleReq {
    skill: String,
    enabled: bool,
}

#[derive(Deserialize, Default)]
struct MarketQuery {
    #[serde(default)]
    refresh: bool,
    domain: Option<String>,
    kind: Option<String>,
    q: Option<String>,
}

#[derive(Deserialize)]
struct MarketInstallReq {
    item_id: String,
    mode: Option<String>,
    harnesses: Option<Vec<String>>,
    #[serde(default)]
    allow_unpinned: Option<bool>,
}

#[derive(Deserialize)]
struct GatewayConfigReq {
    enabled: Option<bool>,
    hotbar: Option<Vec<String>>,
    default_lease_ttl_secs: Option<u64>,
    binary_path: Option<String>,
}

#[derive(Deserialize)]
struct MarketBlueprintReq {
    blueprint_id: String,
}

pub(crate) fn app_data_dir(st: &AppState) -> PathBuf {
    st.manifest_path
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| st.engine.home.join(".plinth"))
}

pub(crate) fn is_loopback_origin(origin: &str) -> bool {
    let trimmed = origin.trim();
    let Some(rest) = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
    else {
        return false;
    };
    let host_port = rest.split('/').next().unwrap_or("");
    if host_port == "localhost" || host_port == "127.0.0.1" || host_port == "[::1]" {
        return true;
    }
    if let Some(port) = host_port
        .strip_prefix("localhost:")
        .or_else(|| host_port.strip_prefix("127.0.0.1:"))
        .or_else(|| host_port.strip_prefix("[::1]:"))
    {
        return !port.is_empty() && port.chars().all(|c| c.is_ascii_digit());
    }
    false
}

pub(crate) fn check_write_auth(headers: &HeaderMap) -> Result<(), Response> {
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        if !is_loopback_origin(origin) {
            return Err((
                StatusCode::FORBIDDEN,
                "cross-origin write rejected; only loopback origins are allowed",
            )
                .into_response());
        }
    }
    let expected = std::env::var("PLINTH_WEB_TOKEN")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            std::env::var("SUBSTRATE_WEB_TOKEN")
                .ok()
                .filter(|s| !s.is_empty())
        });
    let Some(expected) = expected else {
        return Ok(());
    };
    let header_tok = headers
        .get("x-plinth-token")
        .or_else(|| headers.get("x-substrate-token"))
        .and_then(|v| v.to_str().ok())
        .or_else(|| {
            headers
                .get(header::AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.strip_prefix("Bearer "))
        });
    if header_tok == Some(expected.as_str()) {
        Ok(())
    } else {
        Err((StatusCode::UNAUTHORIZED, "missing or invalid PLINTH_WEB_TOKEN").into_response())
    }
}

pub(crate) fn sync_manifest_locked(st: &AppState, m: &mut EnvManifest) -> bool {
    if st.manifest_path.exists() {
        if let Ok(disk) = EnvManifest::load(&st.manifest_path) {
            if disk.sha256() != m.sha256() {
                *m = disk;
                return true;
            }
        }
    }
    false
}

pub fn sync_manifest_from_disk(st: &AppState) -> EnvManifest {
    let disk_opt = if st.manifest_path.exists() {
        EnvManifest::load(&st.manifest_path).ok()
    } else {
        None
    };
    let (changed, current) = {
        let mut m = st.manifest.lock().unwrap();
        if let Some(disk) = disk_opt {
            if disk.sha256() != m.sha256() {
                *m = disk.clone();
                (true, disk)
            } else {
                (false, m.clone())
            }
        } else {
            (false, m.clone())
        }
    };
    if changed {
        let _ = st.guard.reload(&st.engine.home, &current);
    }
    current
}

fn latest_audit_event(st: &AppState) -> Option<AuditEvent> {
    st.engine
        .db
        .list_audit_events(1)
        .ok()
        .and_then(|v| v.into_iter().next())
}

pub(crate) fn unix_secs_to_rfc3339(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        year, m, d, hour, min, sec
    )
}

fn utc_now_rfc3339() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    unix_secs_to_rfc3339(secs)
}

async fn render_loadout_response(st: &Arc<AppState>, manifest: EnvManifest, probe: bool) -> Response {
    let engine = st.engine.clone();
    let home = engine.home.clone();
    let guard_running = !st.guard.status().paused;
    match tokio::task::spawn_blocking(move || {
        build_loadout_view(&home, &manifest, &engine, guard_running, probe)
    })
    .await
    {
        Ok(Ok(view)) => Json(view).into_response(),
        Ok(Err(e)) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

pub fn build_router(state: Arc<AppState>) -> Router {
    let web_dir = std::env::var_os("PLINTH_WEB_DIR").map(PathBuf::from);
    build_router_with_web_dir(state, web_dir)
}

pub fn build_router_with_web_dir(state: Arc<AppState>, web_dir: Option<PathBuf>) -> Router {
    let web_dir = Arc::new(web_dir);
    Router::new()
        .route("/api/v1/workbench", get(v1::api_v1_workbench))
        .route("/api/v1/diagnostics", get(v1::api_v1_diagnostics))
        .route("/api/v1/generations/{id}/diff", get(v1::api_v1_generation_diff))
        .route("/api/v1/equipment/{id}/doc", get(v1::api_v1_equipment_doc))
        .route("/api/v1/equipment/{id}", post(v1::api_v1_equipment_command))
        .route("/api/v1/sets/{id}/apply", post(v1::api_v1_set_apply))
        .route("/api/v1/gateway", post(v1::api_v1_gateway))
        .route("/api/v1/sources", post(v1::api_v1_source_upsert))
        .route("/api/v1/sources/{id}", delete(v1::api_v1_source_delete))
        .route(
            "/api/v1/generations/rollback",
            post(v1::api_v1_generations_rollback),
        )
        .route("/api/v1/generations/gc", post(v1::api_v1_generations_gc))
        .route("/api/v1/apply", post(v1::api_v1_apply))
        .route("/api/v1/manifest/toml", put(v1::api_v1_manifest_toml_put))
        .route("/api/v1/guard/{action}", post(v1::api_v1_guard_action))
        .route(
            "/api/v1/proposals/{id}/approve",
            post(v1::api_v1_proposal_approve),
        )
        .route(
            "/api/v1/proposals/{id}/reject",
            post(v1::api_v1_proposal_reject),
        )
        .route("/api/v1/leases/{id}", delete(v1::api_v1_lease_revoke))
        .route(
            "/api/v1/leases/{id}/promote",
            post(v1::api_v1_lease_promote),
        )
        .route(
            "/api/v1/workspaces",
            get(v1::api_v1_workspaces_list).post(v1::api_v1_workspace_upsert),
        )
        .route("/api/v1/workspaces/pstack-sync", post(v1::api_v1_pstack_sync))
        .route("/api/v1/workspaces/{id}", delete(v1::api_v1_workspace_delete))
        .route(
            "/api/v1/workspaces/{id}/bootstrap",
            post(v1::api_v1_workspace_bootstrap),
        )
        .route("/api/v1/workspaces/{id}/aoci", post(v1::api_v1_workspace_aoci))
        .route("/api/v1/launchpad/status", get(v1::api_v1_launchpad_status))
        .route("/api/v1/launchpad/dispatch", post(v1::api_v1_launchpad_dispatch))
        // Deprecated compatibility routes kept strictly for legacy iter09-14 integration tests.
        // All 24 zero-caller legacy `/api/*` endpoints were removed in v1.0.
        .route("/api/loadout", get(api_loadout))
        .route("/api/loadout/unseal/{name}", post(api_loadout_unseal))
        .route("/api/loadout/skill", post(api_loadout_skill))
        .route("/api/gateway/config", post(api_gateway_config))
        .route("/api/market", get(api_market))
        .route("/api/market/sources", post(api_market_source_upsert))
        .route("/api/market/sources/{id}", delete(api_market_source_delete))
        .route("/api/market/install", post(api_market_install))
        .route("/api/market/blueprint", post(api_market_blueprint))
        .route("/api/mcp/{name}/toggle", post(api_mcp_toggle))
        .route("/api/manifest/toml", get(api_manifest_toml_get).put(api_manifest_toml_put))
        .route("/api/rollback", post(api_rollback))
        .route("/api/guard/pause", post(api_guard_pause))
        .route("/api/guard/resume", post(api_guard_resume))
        .route("/ws/events", get(ws_events))
        .fallback(move |uri: Uri| {
            let dir = web_dir.clone();
            async move { static_handler(uri, dir).await }
        })
        .layer(
            CorsLayer::new()
                .allow_origin(AllowOrigin::predicate(|origin, _| {
                    origin
                        .to_str()
                        .map(is_loopback_origin)
                        .unwrap_or(false)
                }))
                .allow_methods([
                    Method::GET,
                    Method::POST,
                    Method::PUT,
                    Method::DELETE,
                    Method::OPTIONS,
                ])
                .allow_headers([
                    header::CONTENT_TYPE,
                    header::AUTHORIZATION,
                    HeaderName::from_static("x-plinth-token"),
                    HeaderName::from_static("x-substrate-token"),
                ]),
        )
        .with_state(state)
}

/// Bind requested address, or fall back to next free port (+1..+20) if `auto_port` is enabled (I10-04).
pub async fn bind_with_fallback(
    addr: SocketAddr,
    auto_port: bool,
) -> Result<(tokio::net::TcpListener, SocketAddr)> {
    match tokio::net::TcpListener::bind(addr).await {
        Ok(l) => Ok((l, addr)),
        Err(e) if !auto_port => Err(e.into()),
        Err(_) => {
            for offset in 1..=20u16 {
                if let Some(p) = addr.port().checked_add(offset) {
                    let cand = SocketAddr::new(addr.ip(), p);
                    if let Ok(l) = tokio::net::TcpListener::bind(cand).await {
                        return Ok((l, cand));
                    }
                }
            }
            anyhow::bail!("no free port found in range {}..{}", addr.port(), addr.port().saturating_add(20))
        }
    }
}

pub async fn run_server(addr: SocketAddr, auto_port: bool, state: Arc<AppState>) -> Result<SocketAddr> {
    let web_dir = std::env::var_os("PLINTH_WEB_DIR").map(PathBuf::from);
    run_server_with_web_dir(addr, auto_port, state, web_dir).await
}

pub async fn run_server_with_web_dir(
    addr: SocketAddr,
    auto_port: bool,
    state: Arc<AppState>,
    web_dir: Option<PathBuf>,
) -> Result<SocketAddr> {
    if let Some(ref dir) = web_dir {
        info!("Serving Web Console assets live from disk: {}", dir.display());
    }
    // Zero-LLM periodic Working-Set Trace Miner: checks SQLite traces locally in <1ms and
    // pushes a deduplicated Proposal into Web Console only when thrashing or promotions/evictions exist.
    let miner_state = state.clone();
    tokio::spawn(async move {
        let interval_secs: u64 = std::env::var("PLINTH_WORKING_SET_INTERVAL_SECS")
            .ok()
            .and_then(|v| v.parse().ok())
            .filter(|&s| s >= 5)
            .unwrap_or(3600);
        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(interval_secs));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            let st = miner_state.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let manifest = {
                    let mut m = st.manifest.lock().unwrap();
                    if let Ok(disk) = EnvManifest::load(&st.manifest_path) {
                        *m = disk;
                    }
                    m.clone()
                };
                let now_epoch = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs() as i64;
                let since_epoch = now_epoch.saturating_sub(30 * 86_400);
                let tool_traces = st.engine.db.query_tool_traces(since_epoch).unwrap_or_default();
                let skill_traces = st.engine.db.query_skill_traces(since_epoch).unwrap_or_default();
                let active_skills: Vec<String> =
                    plinth_adapters::scan_skills(&st.engine.home, &manifest)
                    .skills
                    .into_iter()
                    .filter(|s| s.enabled)
                    .map(|s| s.name)
                    .collect();
                let report = plinth_core::analyze_full_working_set(
                    &manifest,
                    &tool_traces,
                    &skill_traces,
                    &active_skills,
                    30,
                    3,
                );
                if report.thrashing_detected || report.skills.thrashing_detected {
                    let _ = plinth_core::maybe_queue_working_set_proposal(&st.engine.db, &report);
                }
            })
            .await;
        }
    });
    let app = build_router_with_web_dir(state, web_dir);
    let (listener, bound) = bind_with_fallback(addr, auto_port).await?;
    info!("Plinth Web Console listening on http://{}", bound);
    axum::serve(listener, app).await?;
    Ok(bound)
}

async fn api_loadout(
    State(st): State<Arc<AppState>>,
    Query(q): Query<LoadoutQuery>,
) -> Response {
    let m = sync_manifest_from_disk(&st);
    render_loadout_response(&st, m, q.probe).await
}

async fn api_gateway_config(
    headers: HeaderMap,
    State(st): State<Arc<AppState>>,
    Json(req): Json<GatewayConfigReq>,
) -> Response {
    if let Err(resp) = check_write_auth(&headers) {
        return resp;
    }
    if req.default_lease_ttl_secs == Some(0) {
        return (
            StatusCode::BAD_REQUEST,
            "`default_lease_ttl_secs` must be >= 1",
        )
            .into_response();
    }
    let (prev_toml, cloned) = {
        let mut m = st.manifest.lock().unwrap();
        sync_manifest_locked(&st, &mut m);
        let prev = std::fs::read_to_string(&st.manifest_path).ok();
        if let Some(enabled) = req.enabled {
            m.gateway.enabled = enabled;
        }
        if let Some(hotbar) = req.hotbar {
            m.gateway.hotbar = hotbar;
        }
        if let Some(ttl) = req.default_lease_ttl_secs {
            m.gateway.default_lease_ttl_secs = ttl;
        }
        if let Some(bp) = req.binary_path {
            let trimmed = bp.trim().to_string();
            m.gateway.binary_path = if trimmed.is_empty() { None } else { Some(trimmed) };
        }
        if let Err(e) = m.save(&st.manifest_path) {
            return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
        }
        (prev, m.clone())
    };
    let _ = st.guard.reload(&st.engine.home, &cloned);
    if let Err(e) = st
        .engine
        .apply_with_prev_manifest(&cloned, "web_gateway_config", prev_toml.as_deref())
    {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    let _ = st.engine.db.log_audit(
        "gateway_config",
        "armory",
        "gateway",
        &format!(
            "gateway enabled={} hotbar={:?} ttl={}s",
            cloned.gateway.enabled, cloned.gateway.hotbar, cloned.gateway.default_lease_ttl_secs
        ),
        0.0,
        true,
    );
    render_loadout_response(&st, cloned, false).await
}

async fn api_loadout_unseal(
    headers: HeaderMap,
    State(st): State<Arc<AppState>>,
    AxumPath(name): AxumPath<String>,
) -> Response {
    if let Err(resp) = check_write_auth(&headers) {
        return resp;
    }
    let (changed, prev_toml, cloned) = {
        let mut m = st.manifest.lock().unwrap();
        sync_manifest_locked(&st, &mut m);
        let prev = std::fs::read_to_string(&st.manifest_path).ok();
        let Some(spec) = m.mcp_servers.get_mut(&name) else {
            return (StatusCode::NOT_FOUND, format!("unknown MCP server `{}`", name)).into_response();
        };
        let changed = unseal_mcp_spec(spec);
        if changed {
            if let Err(e) = m.save(&st.manifest_path) {
                return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
            }
        }
        (changed, prev, m.clone())
    };
    if changed {
        let _ = st.guard.reload(&st.engine.home, &cloned);
        if let Err(e) = st
            .engine
            .apply_with_prev_manifest(&cloned, "web_armory_unseal", prev_toml.as_deref())
        {
            return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
        }
        let _ = st.engine.db.log_audit(
            "armory_unseal",
            "armory",
            &format!("mcp_servers.{}", name),
            &format!("Unsealed MCP server `{}`", name),
            0.0,
            true,
        );
    }
    render_loadout_response(&st, cloned, false).await
}

async fn api_loadout_skill(
    headers: HeaderMap,
    State(st): State<Arc<AppState>>,
    Json(req): Json<SkillToggleReq>,
) -> Response {
    if let Err(resp) = check_write_auth(&headers) {
        return resp;
    }
    let skill = req.skill.trim().to_string();
    if skill.is_empty() {
        return (StatusCode::BAD_REQUEST, "`skill` cannot be empty").into_response();
    }
    let (prev_toml, cloned) = {
        let mut m = st.manifest.lock().unwrap();
        sync_manifest_locked(&st, &mut m);
        let prev = std::fs::read_to_string(&st.manifest_path).ok();
        let active_profile = m.active_profile.clone();

        if req.enabled {
            m.skills.disabled.retain(|d| d != &skill);
            if !m.skills.enabled.iter().any(|e| e == "*" || e == &skill) {
                m.skills.enabled.push(skill.clone());
            }
        } else if !m.skills.disabled.iter().any(|d| d == &skill) {
            m.skills.disabled.push(skill.clone());
        }

        if let Some(prof) = m.profiles.get_mut(&active_profile) {
            if let Some(sd) = &mut prof.skills_disabled {
                if req.enabled {
                    sd.retain(|d| d != &skill);
                } else if !sd.iter().any(|d| d == &skill) {
                    sd.push(skill.clone());
                }
            }
            if let Some(se) = &mut prof.skills_enabled {
                if req.enabled && !se.iter().any(|e| e == "*" || e == &skill) {
                    se.push(skill.clone());
                }
            }
        }

        if let Err(e) = m.save(&st.manifest_path) {
            return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
        }
        (prev, m.clone())
    };
    let _ = st.guard.reload(&st.engine.home, &cloned);
    if let Err(e) = st
        .engine
        .apply_with_prev_manifest(&cloned, "web_armory_skill", prev_toml.as_deref())
    {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    let _ = st.engine.db.log_audit(
        "armory_skill",
        "armory",
        &format!("skills.{}", skill),
        &format!("skill {} enabled={}", skill, req.enabled),
        0.0,
        true,
    );
    render_loadout_response(&st, cloned, false).await
}

fn map_market_error(err: anyhow::Error) -> Response {
    let msg = err.to_string();
    let code = if msg.contains("unknown market item") || msg.contains("unknown blueprint") {
        StatusCode::NOT_FOUND
    } else if msg.contains("invalid install mode")
        || msg.contains("validation failed")
        || msg.contains("unpinned")
        || msg.contains("supply-chain policy")
        || msg.contains("unsafe skill name")
        || msg.contains("path traversal")
    {
        StatusCode::BAD_REQUEST
    } else {
        StatusCode::INTERNAL_SERVER_ERROR
    };
    (code, msg).into_response()
}

async fn api_market(
    State(st): State<Arc<AppState>>,
    Query(q): Query<MarketQuery>,
) -> Response {
    let domain_filter = match q.domain.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(d) if d.eq_ignore_ascii_case("all") => None,
        Some(d) => match BusinessDomain::parse(d) {
            Some(dom) => Some(dom),
            None => return (StatusCode::BAD_REQUEST, format!("unknown domain `{}`", d)).into_response(),
        },
        None => None,
    };
    let kind_filter = match q.kind.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(k) if k.eq_ignore_ascii_case("all") => None,
        Some(k) => match MarketItemKind::parse(k) {
            Some(kd) => Some(kd),
            None => return (StatusCode::BAD_REQUEST, format!("unknown kind `{}`", k)).into_response(),
        },
        None => None,
    };

    let manifest = sync_manifest_from_disk(&st);
    let home = st.engine.home.clone();
    let data_dir = app_data_dir(&st);
    let refresh = q.refresh;
    let query_str = q.q;

    match tokio::task::spawn_blocking(move || {
        build_market_catalog(
            &home,
            &data_dir,
            &manifest,
            refresh,
            domain_filter,
            kind_filter,
            query_str.as_deref(),
        )
    })
    .await
    {
        Ok(view) => Json(view).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn api_market_source_upsert(
    headers: HeaderMap,
    State(st): State<Arc<AppState>>,
    Json(mut req): Json<MarketSourceSpec>,
) -> Response {
    if let Err(resp) = check_write_auth(&headers) {
        return resp;
    }
    req.id = req.id.trim().to_string();
    req.name = req.name.trim().to_string();
    req.url = req.url.trim().to_string();
    if let Err(e) = validate_market_source_spec(&req) {
        return (StatusCode::BAD_REQUEST, e.to_string()).into_response();
    }

    let cloned = {
        let mut m = st.manifest.lock().unwrap();
        sync_manifest_locked(&st, &mut m);
        let mut candidate = m.clone();
        if let Some(existing) = candidate.market_sources.iter_mut().find(|s| s.id == req.id) {
            *existing = req.clone();
        } else {
            candidate.market_sources.push(req.clone());
        }
        if let Err(e) = candidate.save(&st.manifest_path) {
            return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
        }
        *m = candidate.clone();
        candidate
    };
    let _ = st.guard.reload(&st.engine.home, &cloned);
    let _ = st.engine.db.log_audit(
        "market_source",
        "armory",
        &format!("market_sources.{}", req.id),
        &format!("Upserted market source `{}` ({:?})", req.name, req.kind),
        0.0,
        true,
    );

    let home = st.engine.home.clone();
    let data_dir = app_data_dir(&st);
    match tokio::task::spawn_blocking(move || {
        build_market_catalog(&home, &data_dir, &cloned, true, None, None, None)
    })
    .await
    {
        Ok(view) => Json(view).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn api_market_source_delete(
    headers: HeaderMap,
    State(st): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if let Err(resp) = check_write_auth(&headers) {
        return resp;
    }
    let cloned = {
        let mut m = st.manifest.lock().unwrap();
        sync_manifest_locked(&st, &mut m);
        let Some(pos) = m.market_sources.iter().position(|s| s.id == id) else {
            return (StatusCode::NOT_FOUND, format!("unknown market source `{}`", id)).into_response();
        };
        let mut candidate = m.clone();
        candidate.market_sources.remove(pos);
        if let Err(e) = candidate.save(&st.manifest_path) {
            return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
        }
        *m = candidate.clone();
        candidate
    };
    let _ = st.guard.reload(&st.engine.home, &cloned);
    let _ = st.engine.db.log_audit(
        "market_source",
        "armory",
        &format!("market_sources.{}", id),
        &format!("Removed market source `{}`", id),
        0.0,
        true,
    );

    let home = st.engine.home.clone();
    let data_dir = app_data_dir(&st);
    match tokio::task::spawn_blocking(move || {
        build_market_catalog(&home, &data_dir, &cloned, false, None, None, None)
    })
    .await
    {
        Ok(view) => Json(view).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn run_market_mutation<T, F>(
    st: Arc<AppState>,
    report_key: &'static str,
    mutate: F,
) -> Response
where
    T: serde::Serialize + Send + 'static,
    F: FnOnce(&std::path::Path, &std::path::Path, &mut EnvManifest) -> anyhow::Result<T>
        + Send
        + 'static,
{
    let res = tokio::task::spawn_blocking(move || -> Result<Response, Response> {
        let home = st.engine.home.clone();
        let data_dir = app_data_dir(&st);
        let (report, updated_manifest) = {
            let mut m = st.manifest.lock().unwrap();
            sync_manifest_locked(&st, &mut m);
            let mut candidate = m.clone();
            let rep = mutate(&home, &data_dir, &mut candidate).map_err(map_market_error)?;
            *m = candidate.clone();
            (rep, candidate)
        };
        let _ = st.guard.reload(&home, &updated_manifest);
        let guard_running = !st.guard.status().paused;
        let market =
            build_market_catalog(&home, &data_dir, &updated_manifest, false, None, None, None);
        let loadout =
            build_loadout_view(&home, &updated_manifest, &st.engine, guard_running, false)
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response())?;
        let mut body = serde_json::Map::new();
        body.insert(
            report_key.into(),
            serde_json::to_value(report).map_err(|e| {
                (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response()
            })?,
        );
        body.insert(
            "market".into(),
            serde_json::to_value(market).map_err(|e| {
                (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response()
            })?,
        );
        body.insert(
            "loadout".into(),
            serde_json::to_value(loadout).map_err(|e| {
                (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response()
            })?,
        );
        Ok(Json(serde_json::Value::Object(body)).into_response())
    })
    .await;

    match res {
        Ok(Ok(resp)) | Ok(Err(resp)) => resp,
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn api_market_install(
    headers: HeaderMap,
    State(st): State<Arc<AppState>>,
    Json(req): Json<MarketInstallReq>,
) -> Response {
    if let Err(resp) = check_write_auth(&headers) {
        return resp;
    }
    let item_id = req.item_id.trim().to_string();
    if item_id.is_empty() {
        return (StatusCode::BAD_REQUEST, "`item_id` cannot be empty").into_response();
    }
    let mode = req
        .mode
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("equip")
        .to_string();
    if !matches!(mode.as_str(), "equip" | "stash") {
        return (
            StatusCode::BAD_REQUEST,
            format!("invalid `mode` `{}` (expected `equip` or `stash`)", mode),
        )
            .into_response();
    }

    let st_bg = st.clone();
    let harnesses = req.harnesses;
    let allow_unpinned = req.allow_unpinned.unwrap_or(false);
    run_market_mutation(st, "install", move |home, data_dir, candidate| {
        install_market_item(
            home,
            data_dir,
            candidate,
            &st_bg.manifest_path,
            &st_bg.engine,
            &item_id,
            &mode,
            harnesses,
            "web_armory",
            allow_unpinned,
        )
    })
    .await
}

async fn api_market_blueprint(
    headers: HeaderMap,
    State(st): State<Arc<AppState>>,
    Json(req): Json<MarketBlueprintReq>,
) -> Response {
    if let Err(resp) = check_write_auth(&headers) {
        return resp;
    }
    let blueprint_id = req.blueprint_id.trim().to_string();
    if blueprint_id.is_empty() {
        return (StatusCode::BAD_REQUEST, "`blueprint_id` cannot be empty").into_response();
    }

    let st_bg = st.clone();
    run_market_mutation(st, "blueprint", move |home, data_dir, candidate| {
        apply_business_blueprint(
            home,
            data_dir,
            candidate,
            &st_bg.manifest_path,
            &st_bg.engine,
            &blueprint_id,
            "web_armory",
        )
    })
    .await
}

async fn api_mcp_toggle(
    headers: HeaderMap,
    State(st): State<Arc<AppState>>,
    AxumPath(name): AxumPath<String>,
) -> Response {
    if let Err(resp) = check_write_auth(&headers) {
        return resp;
    }
    let updated_enabled;
    let (prev_toml, cloned) = {
        let mut m = st.manifest.lock().unwrap();
        sync_manifest_locked(&st, &mut m);
        let prev = std::fs::read_to_string(&st.manifest_path).ok();
        let Some(spec) = m.mcp_servers.get_mut(&name) else {
            return (StatusCode::NOT_FOUND, format!("unknown MCP server `{}`", name)).into_response();
        };
        spec.enabled = !spec.enabled;
        updated_enabled = spec.enabled;
        if let Err(e) = m.save(&st.manifest_path) {
            return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
        }
        (prev, m.clone())
    };
    let _ = st.guard.reload(&st.engine.home, &cloned);
    let apply_res = st
        .engine
        .apply_with_prev_manifest(&cloned, "web_mcp_toggle", prev_toml.as_deref())
        .ok();
    Json(serde_json::json!({
        "name": name,
        "enabled": updated_enabled,
        "apply": apply_res,
    }))
    .into_response()
}

async fn api_manifest_toml_get(State(st): State<Arc<AppState>>) -> Response {
    let m = sync_manifest_from_disk(&st);
    match toml::to_string_pretty(&m) {
        Ok(s) => Json(serde_json::json!({ "toml": s })).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn api_manifest_toml_put(
    headers: HeaderMap,
    State(st): State<Arc<AppState>>,
    Json(req): Json<ManifestTomlReq>,
) -> Response {
    if let Err(resp) = check_write_auth(&headers) {
        return resp;
    }
    let parsed: EnvManifest = match toml::from_str(&req.toml) {
        Ok(m) => m,
        Err(e) => return (StatusCode::BAD_REQUEST, format!("TOML syntax error: {}", e)).into_response(),
    };
    let val = parsed.validate();
    if !val.valid {
        return (StatusCode::BAD_REQUEST, Json(val)).into_response();
    }
    let prev_toml = std::fs::read_to_string(&st.manifest_path).ok();
    if let Err(e) = parsed.save(&st.manifest_path) {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    *st.manifest.lock().unwrap() = parsed.clone();
    let _ = st.guard.reload(&st.engine.home, &parsed);
    let apply_res = st
        .engine
        .apply_with_prev_manifest(&parsed, "web_manifest_put", prev_toml.as_deref())
        .ok();
    Json(serde_json::json!({ "saved": true, "validation": val, "apply": apply_res })).into_response()
}

async fn api_rollback(
    State(st): State<Arc<AppState>>,
    Json(req): Json<RollbackReq>,
) -> Response {
    let dry_run = req.dry_run.unwrap_or(false);
    match st.engine.rollback_filtered(
        req.snapshot_id.as_deref(),
        req.harness.as_deref(),
        None,
        dry_run,
    ) {
        Ok(r) => {
            if !dry_run {
                let reloaded = sync_manifest_from_disk(&st);
                let _ = st.guard.reload(&st.engine.home, &reloaded);
            }
            Json(r).into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn api_guard_pause(
    State(st): State<Arc<AppState>>,
    Json(req): Json<PauseReq>,
) -> Response {
    let dur = req.duration_secs.map(Duration::from_secs);
    st.guard.pause(dur);
    Json(st.guard.status()).into_response()
}

async fn api_guard_resume(State(st): State<Arc<AppState>>) -> Response {
    st.guard.resume();
    Json(st.guard.status()).into_response()
}

async fn ws_events(ws: WebSocketUpgrade, State(st): State<Arc<AppState>>) -> Response {
    ws.on_upgrade(move |socket| handle_ws(socket, st))
}

async fn handle_ws(mut socket: WebSocket, st: Arc<AppState>) {
    let mut rx = st.guard.subscribe();
    let mut last_mtime = std::fs::metadata(&st.manifest_path)
        .and_then(|m| m.modified())
        .ok();
    let mut last_sha = std::fs::read(&st.manifest_path)
        .ok()
        .map(|b| CasStore::sha256_bytes(&b));
    let mut last_audit_id = latest_audit_event(&st).map(|e| e.id).unwrap_or(0);

    let mut interval = tokio::time::interval(Duration::from_millis(200));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    interval.tick().await;

    loop {
        tokio::select! {
            recv_res = rx.recv() => {
                match recv_res {
                    Ok(ev) => {
                        if let Ok(text) = serde_json::to_string(&ev) {
                            if socket.send(Message::Text(text.into())).await.is_err() {
                                break;
                            }
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
            ws_msg = socket.recv() => {
                match ws_msg {
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(Message::Ping(payload))) => {
                        if socket.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(_)) => {}
                    Some(Err(_)) => break,
                }
            }
            _ = interval.tick() => {
                let cur_mtime = std::fs::metadata(&st.manifest_path)
                    .and_then(|m| m.modified())
                    .ok();
                let cur_sha = std::fs::read(&st.manifest_path)
                    .ok()
                    .map(|b| CasStore::sha256_bytes(&b));
                let latest_audit = latest_audit_event(&st);
                let cur_audit_id = latest_audit.as_ref().map(|e| e.id).unwrap_or(0);

                if cur_mtime != last_mtime || cur_sha != last_sha || cur_audit_id != last_audit_id {
                    last_mtime = cur_mtime;
                    last_sha = cur_sha;
                    last_audit_id = cur_audit_id;
                    let synced = sync_manifest_from_disk(&st);
                    let _ = st.guard.reload(&st.engine.home, &synced);

                    let detail = match latest_audit {
                        Some(ref ev) if ev.id == cur_audit_id && cur_audit_id > 0 => {
                            format!("Synced update ({}: {})", ev.event_type, ev.detail)
                        }
                        _ => format!("Reloaded manifest from {}", st.manifest_path.display()),
                    };
                    let ev = GuardEvent {
                        ts: latest_audit.map(|e| e.ts).unwrap_or_else(utc_now_rfc3339),
                        event_type: "loadout_sync".into(),
                        harness: "armory".into(),
                        target_path: st.manifest_path.to_string_lossy().to_string(),
                        detail,
                        latency_ms: 0.0,
                        healed: false,
                    };
                    if let Ok(text) = serde_json::to_string(&ev) {
                        if socket.send(Message::Text(text.into())).await.is_err() {
                            break;
                        }
                    }
                }
            }
        }
    }
}

fn resolve_disk_web_asset(root: &std::path::Path, key: &str) -> Option<(PathBuf, Vec<u8>)> {
    if key.split('/').any(|seg| seg == ".." || seg.is_empty()) {
        return None;
    }
    let root_canon = std::fs::canonicalize(root).ok()?;
    let candidate = root.join(key);
    let target = if candidate.is_file() {
        candidate
    } else {
        root.join("index.html")
    };
    let canon = std::fs::canonicalize(&target).ok()?;
    if !canon.starts_with(&root_canon) {
        return None;
    }
    let bytes = std::fs::read(&canon).ok()?;
    Some((canon, bytes))
}

async fn static_handler(uri: Uri, web_dir: Arc<Option<PathBuf>>) -> Response {
    let path = uri.path().trim_start_matches('/');
    let key = if path.is_empty() { "index.html" } else { path };

    if let Some(ref dir) = *web_dir {
        if let Some((served_path, bytes)) = resolve_disk_web_asset(dir, key) {
            let mime = mime_guess::from_path(&served_path).first_or_octet_stream();
            return (
                [
                    (header::CONTENT_TYPE, mime.as_ref().to_string()),
                    (header::CACHE_CONTROL, "no-store".to_string()),
                ],
                bytes,
            )
                .into_response();
        }
        return (StatusCode::NOT_FOUND, "Web UI asset not found in --web-dir").into_response();
    }

    if let Some(asset) = WebAssets::get(key).or_else(|| WebAssets::get("index.html")) {
        let mime = mime_guess::from_path(key).first_or_octet_stream();
        (
            [(header::CONTENT_TYPE, mime.as_ref())],
            asset.data.into_owned(),
        )
            .into_response()
    } else {
        (StatusCode::NOT_FOUND, "Web UI bundle not found").into_response()
    }
}

#[cfg(test)]
mod web_dir_tests {
    use super::{check_write_auth, is_loopback_origin, resolve_disk_web_asset};
    use axum::http::{header, HeaderMap, HeaderValue, StatusCode};

    #[test]
    fn loopback_origin_policy_blocks_cross_origin_writes() {
        assert!(is_loopback_origin("http://127.0.0.1:4242"));
        assert!(is_loopback_origin("http://localhost:5173"));
        assert!(is_loopback_origin("http://[::1]:4242"));
        assert!(is_loopback_origin("http://localhost"));
        assert!(!is_loopback_origin("https://evil.example.com"));
        assert!(!is_loopback_origin("http://localhost.evil.com"));
        assert!(!is_loopback_origin("http://127.0.0.1.evil.com:4242"));
        assert!(!is_loopback_origin("null"));

        let mut evil_headers = HeaderMap::new();
        evil_headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://evil.example.com"),
        );
        let err = check_write_auth(&evil_headers).unwrap_err();
        assert_eq!(err.status(), StatusCode::FORBIDDEN);

        let mut local_headers = HeaderMap::new();
        local_headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://127.0.0.1:4242"),
        );
        if std::env::var("PLINTH_WEB_TOKEN").is_err() && std::env::var("SUBSTRATE_WEB_TOKEN").is_err() {
            assert!(check_write_auth(&local_headers).is_ok());
        }
    }

    #[test]
    fn disk_web_dir_serves_assets_and_blocks_traversal() {
        let dir = std::env::temp_dir().join(format!(
            "plinth-web-dir-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        std::fs::write(dir.join("index.html"), "<html>dev-live</html>").unwrap();
        std::fs::write(dir.join("assets/app.js"), "console.log(1);").unwrap();

        let (p, body) = resolve_disk_web_asset(&dir, "assets/app.js").unwrap();
        assert!(p.ends_with("assets/app.js"));
        assert_eq!(body, b"console.log(1);");

        // SPA fallback to index.html
        let (p2, body2) = resolve_disk_web_asset(&dir, "nonexistent/route").unwrap();
        assert!(p2.ends_with("index.html"));
        assert_eq!(body2, b"<html>dev-live</html>");

        // Path traversal must be rejected
        assert!(resolve_disk_web_asset(&dir, "../etc/passwd").is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
