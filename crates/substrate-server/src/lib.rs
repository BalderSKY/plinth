use anyhow::Result;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::http::{header, StatusCode, Uri};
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
    run_audit, scan_skills, ProjectionEngine,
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
}

#[derive(Deserialize)]
struct ProfileReq {
    profile: String,
}

pub async fn run_server(addr: SocketAddr, state: Arc<AppState>) -> Result<()> {
    let app = Router::new()
        .route("/api/status", get(api_status))
        .route("/api/plan", get(api_plan))
        .route("/api/validate", get(api_validate))
        .route("/api/audit", get(api_audit))
        .route("/api/skills", get(api_skills))
        .route("/api/hooks", get(api_hooks))
        .route("/api/mcp/health", get(api_mcp_health))
        .route("/api/magpie", get(api_magpie))
        .route("/api/events", get(api_events))
        .route("/api/snapshots", get(api_snapshots))
        .route("/api/manifest", get(api_manifest))
        .route("/api/profiles", get(api_profiles))
        .route("/api/bundle/export", get(api_bundle_export))
        .route("/api/bundle/lock", get(api_bundle_lock))
        .route("/api/apply", post(api_apply))
        .route("/api/rollback", post(api_rollback))
        .route("/api/profile", post(api_profile))
        .route("/ws/events", get(ws_events))
        .fallback(static_handler)
        .layer(CorsLayer::permissive())
        .with_state(state);

    info!("Substrate Web Console listening on http://{}", addr);
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app).await?;
    Ok(())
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

async fn api_apply(State(st): State<Arc<AppState>>) -> Response {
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
    match st.engine.rollback(req.snapshot_id.as_deref()) {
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
