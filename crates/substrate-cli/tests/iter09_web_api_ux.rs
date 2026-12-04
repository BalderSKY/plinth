use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use substrate_adapters::ProjectionEngine;
use substrate_core::{EnvManifest, McpServerSpec};
use substrate_guard::start_drift_guard;
use substrate_server::{build_router, AppState};
use tempfile::TempDir;

#[tokio::test]
async fn iter09_web_api_mcp_toggle_manifest_toml_validation_and_guard_controls() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().to_path_buf();
    let data = home.join(".substrate");
    let manifest_path = data.join("env.toml");

    let mut m = EnvManifest::default();
    m.mcp_servers.insert("srv1".into(), McpServerSpec {
        enabled: true,
        transport: None,
        command: Some("/usr/bin/echo".into()),
        args: vec!["ok".into()],
        cwd: None,
        url: None,
        headers: BTreeMap::new(),
        timeout_secs: None,
        env: BTreeMap::new(),
        env_vars: vec![],
        enabled_tools: vec![],
        disabled_tools: vec![],
        harnesses: vec!["claude".into()],
    });
    m.save(&manifest_path).unwrap();

    let engine = Arc::new(ProjectionEngine::new(home.clone(), &data).unwrap());
    engine.apply(&m, "init").unwrap();
    let guard = start_drift_guard(engine.clone(), m.clone()).unwrap();

    let state = Arc::new(AppState {
        engine,
        manifest_path: manifest_path.clone(),
        manifest: Mutex::new(m),
        guard,
    });

    // Bind ephemeral port 0
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = build_router(state.clone());
    let srv_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // Simple raw HTTP helper over tokio TcpStream (zero extra dev-dependencies!)
    async fn http_req(addr: std::net::SocketAddr, method: &str, path: &str, body: &str) -> (u16, String) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        let req = format!(
            "{} {} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            method,
            path,
            body.len(),
            body
        );
        s.write_all(req.as_bytes()).await.unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).await.unwrap();
        let status = resp
            .lines()
            .next()
            .unwrap_or("")
            .split_whitespace()
            .nth(1)
            .and_then(|c| c.parse::<u16>().ok())
            .unwrap_or(0);
        let resp_body = resp.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default();
        (status, resp_body)
    }

    // I9-01: Toggle MCP server disabled -> enabled=false
    let (code, body) = http_req(addr, "POST", "/api/mcp/srv1/toggle", "{}").await;
    assert_eq!(code, 200, "toggle failed: {}", body);
    assert!(body.contains("\"enabled\":false"));

    // I9-02 & I9-03: GET /api/manifest/toml + PUT invalid TOML returns 400
    let (code, body) = http_req(addr, "GET", "/api/manifest/toml", "").await;
    assert_eq!(code, 200);
    assert!(body.contains("srv1"));

    let (code, _) = http_req(addr, "PUT", "/api/manifest/toml", r#"{"toml":"not = [valid toml"}"#).await;
    assert_eq!(code, 400);

    // I8/I9: Guard pause & resume endpoints
    let (code, body) = http_req(addr, "POST", "/api/guard/pause", r#"{"duration_secs":60}"#).await;
    assert_eq!(code, 200);
    assert!(body.contains("\"paused\":true"));

    let (code, body) = http_req(addr, "POST", "/api/guard/resume", "{}").await;
    assert_eq!(code, 200);
    assert!(body.contains("\"paused\":false"));

    // Embedded React HTML served at /
    let (code, html) = http_req(addr, "GET", "/", "").await;
    assert_eq!(code, 200);
    assert!(html.contains("SUBSTRATE") || html.contains("Substrate"));

    state.guard.stop();
    srv_handle.abort();
}
