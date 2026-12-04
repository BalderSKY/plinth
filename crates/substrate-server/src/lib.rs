use anyhow::Result;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path as AxumPath, State};
use axum::http::{header, HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use rust_embed::Embed;
use serde::Deserialize;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use substrate_adapters::{
    check_mcp_health, export_portable_bundle, generate_lockfile, inspect_magpie, lint_hooks,
    run_audit, run_doctor, scan_skills, ProjectionEngine,
};
use substrate_core::EnvManifest;
use substrate_guard::GuardHandle;
use tower_http::cors::CorsLayer;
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
struct GcReq {
    keep_snapshots: Option<usize>,
    dry_run: Option<bool>,
}

#[derive(Deserialize)]
struct PauseReq {
    duration_secs: Option<u64>,
}

#[derive(Deserialize)]
struct ProfileReq {
    profile: String,
}

#[derive(Deserialize)]
struct ManifestTomlReq {
    toml: String,
}

fn check_write_auth(headers: &HeaderMap) -> Result<(), Response> {
    let Ok(expected) = std::env::var("SUBSTRATE_WEB_TOKEN") else {
        return Ok(());
    };
    if expected.is_empty() {
        return Ok(());
    }
    let header_tok = headers
        .get("x-substrate-token")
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
        Err((StatusCode::UNAUTHORIZED, "missing or invalid SUBSTRATE_WEB_TOKEN").into_response())
    }
}

pub fn build_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/api/status", get(api_status))
        .route("/api/plan", get(api_plan))
        .route("/api/validate", get(api_validate))
        .route("/api/doctor", get(api_doctor))
        .route("/api/audit", get(api_audit))
        .route("/api/skills", get(api_skills))
        .route("/api/hooks", get(api_hooks))
        .route("/api/mcp/health", get(api_mcp_health))
        .route("/api/mcp/{name}/toggle", post(api_mcp_toggle))
        .route("/api/magpie", get(api_magpie))
        .route("/api/events", get(api_events))
        .route("/api/snapshots", get(api_snapshots))
        .route("/api/snapshots/create", post(api_snapshot_create))
        .route("/api/snapshots/{id}/diff", get(api_snapshot_diff))
        .route("/api/gc", post(api_gc))
        .route("/api/manifest", get(api_manifest))
        .route("/api/manifest/toml", get(api_manifest_toml_get).put(api_manifest_toml_put))
        .route("/api/profiles", get(api_profiles))
        .route("/api/bundle/export", get(api_bundle_export))
        .route("/api/bundle/lock", get(api_bundle_lock))
        .route("/api/apply", post(api_apply))
        .route("/api/rollback", post(api_rollback))
        .route("/api/profile", post(api_profile))
        .route("/api/guard/status", get(api_guard_status))
        .route("/api/guard/pause", post(api_guard_pause))
        .route("/api/guard/resume", post(api_guard_resume))
        .route("/api/guard/reset-breakers", post(api_guard_reset_breakers))
        .route("/ws/events", get(ws_events))
        .fallback(static_handler)
        .layer(CorsLayer::permissive())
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
    let app = build_router(state);
    let (listener, bound) = bind_with_fallback(addr, auto_port).await?;
    info!("Substrate Web Console listening on http://{}", bound);
    axum::serve(listener, app).await?;
    Ok(bound)
}

async fn api_status(State(st): State<Arc<AppState>>) -> Response {
    let m = st.manifest.lock().unwrap().clone();
    match st.engine.status(&m) {
        Ok(r) => Json(r).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn api_plan(State(st): State<Arc<AppState>>) -> Response {
    let m = st.manifest.lock().unwrap().clone();
    match st.engine.plan(&m) {
        Ok(r) => Json(r).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn api_validate(State(st): State<Arc<AppState>>) -> Response {
    let m = st.manifest.lock().unwrap().clone();
    Json(m.validate()).into_response()
}

async fn api_doctor(State(st): State<Arc<AppState>>) -> Response {
    let data_dir = st
        .manifest_path
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| st.engine.home.join(".substrate"));
    Json(run_doctor(&st.engine.home, &data_dir)).into_response()
}

async fn api_audit(State(st): State<Arc<AppState>>) -> Response {
    let m = st.manifest.lock().unwrap().clone();
    Json(run_audit(&st.engine.home, &m)).into_response()
}

async fn api_skills(State(st): State<Arc<AppState>>) -> Response {
    let m = st.manifest.lock().unwrap().clone();
    Json(scan_skills(&st.engine.home, &m)).into_response()
}

async fn api_hooks(State(st): State<Arc<AppState>>) -> Response {
    let m = st.manifest.lock().unwrap().clone();
    Json(lint_hooks(&st.engine.home, &m)).into_response()
}

async fn api_mcp_health(State(st): State<Arc<AppState>>) -> Response {
    let m = st.manifest.lock().unwrap().clone();
    Json(check_mcp_health(&m, false, 2000)).into_response()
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
    let cloned = {
        let mut m = st.manifest.lock().unwrap();
        let Some(spec) = m.mcp_servers.get_mut(&name) else {
            return (StatusCode::NOT_FOUND, format!("unknown MCP server `{}`", name)).into_response();
        };
        spec.enabled = !spec.enabled;
        updated_enabled = spec.enabled;
        if let Err(e) = m.save(&st.manifest_path) {
            return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
        }
        m.clone()
    };
    let _ = st.guard.reload(&st.engine.home, &cloned);
    let apply_res = st.engine.apply(&cloned, "web_mcp_toggle").ok();
    Json(serde_json::json!({
        "name": name,
        "enabled": updated_enabled,
        "apply": apply_res,
    }))
    .into_response()
}

async fn api_manifest_toml_get(State(st): State<Arc<AppState>>) -> Response {
    let m = st.manifest.lock().unwrap().clone();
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
    if let Err(e) = parsed.save(&st.manifest_path) {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    *st.manifest.lock().unwrap() = parsed.clone();
    let _ = st.guard.reload(&st.engine.home, &parsed);
    Json(serde_json::json!({ "saved": true, "validation": val })).into_response()
}

async fn api_magpie(State(st): State<Arc<AppState>>) -> Response {
    Json(inspect_magpie(&st.engine.home)).into_response()
}

async fn api_events(State(st): State<Arc<AppState>>) -> Response {
    match st.engine.db.list_audit_events(60) {
        Ok(r) => Json(r).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn api_snapshots(State(st): State<Arc<AppState>>) -> Response {
    match st.engine.db.list_snapshots(25) {
        Ok(r) => Json(r).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn api_snapshot_create(State(st): State<Arc<AppState>>) -> Response {
    let m = st.manifest.lock().unwrap().clone();
    match st.engine.create_manual_snapshot(&m, "web_manual", true) {
        Ok(id) => Json(serde_json::json!({ "snapshot_id": id })).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

async fn api_snapshot_diff(
    State(st): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    match st.engine.snapshot_diff(&id) {
        Ok(r) => Json(r).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn api_gc(State(st): State<Arc<AppState>>, Json(req): Json<GcReq>) -> Response {
    let keep = req.keep_snapshots.unwrap_or(10);
    let dry = req.dry_run.unwrap_or(false);
    match st.engine.gc(keep, dry) {
        Ok(r) => Json(r).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn api_manifest(State(st): State<Arc<AppState>>) -> Response {
    let m = st.manifest.lock().unwrap().clone();
    Json(m).into_response()
}

async fn api_profiles(State(st): State<Arc<AppState>>) -> Response {
    let m = st.manifest.lock().unwrap().clone();
    let list: Vec<serde_json::Value> = m
        .profiles
        .iter()
        .map(|(name, spec)| {
            let res = m.resolved(Some(name));
            serde_json::json!({
                "name": name,
                "active": name == &m.active_profile,
                "description": spec.description,
                "extends": spec.extends,
                "inherit_global_mcp": spec.inherit_global_mcp,
                "resolved_mcp_count": res.mcp_servers.len(),
                "resolved_rules_count": res.rules.len(),
            })
        })
        .collect();
    Json(list).into_response()
}

async fn api_bundle_export(State(st): State<Arc<AppState>>) -> Response {
    let m = st.manifest.lock().unwrap().clone();
    Json(export_portable_bundle(&st.engine.home, &m)).into_response()
}

async fn api_bundle_lock(State(st): State<Arc<AppState>>) -> Response {
    let m = st.manifest.lock().unwrap().clone();
    Json(generate_lockfile(&st.engine.home, &m)).into_response()
}

async fn api_apply(headers: HeaderMap, State(st): State<Arc<AppState>>) -> Response {
    if let Err(resp) = check_write_auth(&headers) {
        return resp;
    }
    let m = st.manifest.lock().unwrap().clone();
    match st.engine.apply(&m, "web_apply") {
        Ok(r) => {
            let _ = st.guard.reload(&st.engine.home, &m);
            Json(r).into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn api_rollback(
    State(st): State<Arc<AppState>>,
    Json(req): Json<RollbackReq>,
) -> Response {
    match st.engine.rollback_filtered(
        req.snapshot_id.as_deref(),
        req.harness.as_deref(),
        None,
        req.dry_run.unwrap_or(false),
    ) {
        Ok(r) => Json(r).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn api_profile(
    State(st): State<Arc<AppState>>,
    Json(req): Json<ProfileReq>,
) -> Response {
    let mut m = st.manifest.lock().unwrap();
    if !m.profiles.contains_key(&req.profile) {
        return (
            StatusCode::BAD_REQUEST,
            format!("unknown profile `{}`", req.profile),
        )
            .into_response();
    }
    m.active_profile = req.profile.clone();
    if let Err(e) = m.save(&st.manifest_path) {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    let cloned = m.clone();
    drop(m);
    let _ = st.guard.reload(&st.engine.home, &cloned);
    match st.engine.apply(&cloned, "profile_switch") {
        Ok(r) => Json(r).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn api_guard_status(State(st): State<Arc<AppState>>) -> Response {
    Json(st.guard.status()).into_response()
}

async fn api_guard_pause(
    State(st): State<Arc<AppState>>,
    Json(req): Json<PauseReq>,
) -> Response {
    let dur = req.duration_secs.map(std::time::Duration::from_secs);
    st.guard.pause(dur);
    Json(st.guard.status()).into_response()
}

async fn api_guard_resume(State(st): State<Arc<AppState>>) -> Response {
    st.guard.resume();
    Json(st.guard.status()).into_response()
}

async fn api_guard_reset_breakers(State(st): State<Arc<AppState>>) -> Response {
    let cleared = st.guard.reset_breakers();
    Json(serde_json::json!({ "cleared": cleared, "status": st.guard.status() })).into_response()
}

async fn ws_events(ws: WebSocketUpgrade, State(st): State<Arc<AppState>>) -> Response {
    ws.on_upgrade(move |socket| handle_ws(socket, st))
}

async fn handle_ws(mut socket: WebSocket, st: Arc<AppState>) {
    let mut rx = st.guard.subscribe();
    while let Ok(ev) = rx.recv().await {
        if let Ok(text) = serde_json::to_string(&ev) {
            if socket.send(Message::Text(text.into())).await.is_err() {
                break;
            }
        }
    }
}

async fn static_handler(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    let key = if path.is_empty() { "index.html" } else { path };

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
