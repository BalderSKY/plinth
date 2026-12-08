use serde_json::Value;
use std::collections::BTreeMap;
use std::net::SocketAddr;
use plinth_adapters::ProjectionEngine;
use plinth_core::{AgentProposalRow, EnvManifest, McpServerSpec, SessionLeaseRow};
use plinth_guard::start_drift_guard;
use plinth_server::{build_router, AppState};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

async fn http_req(addr: SocketAddr, method: &str, path: &str, body: &str) -> (u16, Value) {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut resp = Vec::new();
    stream.read_to_end(&mut resp).await.unwrap();
    let raw = String::from_utf8_lossy(&resp);
    let (head, body_str) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    let json = serde_json::from_str(body_str).unwrap_or_else(|_| Value::String(body_str.to_string()));
    (status, json)
}

#[tokio::test]
async fn iter16_v1_contract_revision_conflict_leases_and_proposals() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let tmp = std::env::temp_dir().join(format!("plinth-iter16-{nonce}"));
    let home = tmp.join("home");
    let data = tmp.join("data");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&data).unwrap();

    let mut manifest = EnvManifest::default();
    manifest.mcp_servers.insert(
        "codegraph".into(),
        McpServerSpec {
            enabled: true,
            transport: None,
            command: Some("echo".into()),
            args: vec!["ok".into()],
            cwd: None,
            url: None,
            headers: BTreeMap::new(),
            timeout_secs: None,
            env: BTreeMap::new(),
            env_vars: Vec::new(),
            enabled_tools: Vec::new(),
            disabled_tools: Vec::new(),
            harnesses: vec!["claude".into(), "codex".into()],
        },
    );
    let manifest_path = data.join("env.toml");
    manifest.save(&manifest_path).unwrap();

    let engine = std::sync::Arc::new(ProjectionEngine::new(home.clone(), &data).unwrap());
    let guard = start_drift_guard(engine.clone(), manifest.clone()).unwrap();
    let state = std::sync::Arc::new(AppState {
        engine: engine.clone(),
        guard,
        manifest: std::sync::Mutex::new(manifest),
        manifest_path: manifest_path.clone(),
    });

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = build_router(state);
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    // 1. Validate live /api/v1/workbench against docs/api-v1.schema.json required keys
    let schema_raw = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/api-v1.schema.json"),
    )
    .unwrap();
    let schema: Value = serde_json::from_str(&schema_raw).unwrap();
    let req_fields = schema["$defs"]["WorkbenchState"]["required"]
        .as_array()
        .unwrap();

    let (code, wb) = http_req(addr, "GET", "/api/v1/workbench", "").await;
    assert_eq!(code, 200);
    for field in req_fields {
        let k = field.as_str().unwrap();
        assert!(wb.get(k).is_some(), "WorkbenchState missing required schema key `{}`", k);
    }
    let rev = wb["revision"].as_str().unwrap().to_string();
    assert!(rev.starts_with("rev-"), "revision should start with rev-, got {}", rev);

    // 2. Stale expected_revision must return 409 REVISION_CONFLICT with structured ApiError
    let (code, conflict) = http_req(
        addr,
        "POST",
        "/api/v1/equipment/codegraph",
        r#"{"action":"stash","expected_revision":"rev-stale000000"}"#,
    )
    .await;
    assert_eq!(code, 409);
    assert_eq!(conflict["ok"], false);
    assert_eq!(conflict["code"], "REVISION_CONFLICT");
    assert_eq!(conflict["retryable"], true);
    assert_eq!(conflict["current_revision"], rev);

    // 3. Session lease surfaces in workbench and can be promoted / revoked
    let now_epoch = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let expires_epoch = now_epoch + 900;
    let lease_spec = McpServerSpec {
        enabled: true,
        transport: None,
        command: Some("echo".into()),
        args: vec!["pg".into()],
        cwd: None,
        url: None,
        headers: BTreeMap::new(),
        timeout_secs: None,
        env: BTreeMap::new(),
        env_vars: Vec::new(),
        enabled_tools: Vec::new(),
        disabled_tools: Vec::new(),
        harnesses: vec!["claude".into()],
    };
    engine
        .db
        .upsert_session_lease(&SessionLeaseRow {
            id: "lease-pg".into(),
            equipment_id: "pg_mcp".into(),
            agent: "claude-code".into(),
            reason: "Inspect schema".into(),
            pin_hotbar: true,
            scope: "read_only".into(),
            spec_json: serde_json::to_string(&lease_spec).unwrap(),
            created_at: format!("{now_epoch}"),
            expires_at: format!("{expires_epoch}"),
            expires_at_epoch: expires_epoch,
        })
        .unwrap();

    let (code, wb_leased) = http_req(addr, "GET", "/api/v1/workbench", "").await;
    assert_eq!(code, 200);
    assert_eq!(wb_leased["leases"].as_array().unwrap().len(), 1);
    assert!(wb_leased["equipment"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["id"] == "pg_mcp" && e["ownership"] == "leased"));

    let (code, promoted) = http_req(addr, "POST", "/api/v1/leases/lease-pg/promote", "{}").await;
    assert_eq!(code, 200);
    assert_eq!(promoted["ok"], true);
    assert!(promoted["workbench"]["leases"].as_array().unwrap().is_empty());
    assert!(promoted["workbench"]["equipment"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["id"] == "pg_mcp" && e["ownership"] == "equipped"));

    // 4. Proposal approve & reject lifecycle
    engine
        .db
        .insert_proposal(&AgentProposalRow {
            id: "prop-1".into(),
            agent: "codex".into(),
            action: "disable".into(),
            target_id: "codegraph".into(),
            summary: "Reduce context load".into(),
            delta_tokens: -450,
            payload_json: r#"{"action":"disable","server":"codegraph"}"#.into(),
            status: "pending".into(),
            created_at: format!("{now_epoch}"),
        })
        .unwrap();

    let (code, wb_prop) = http_req(addr, "GET", "/api/v1/workbench", "").await;
    assert_eq!(code, 200);
    assert_eq!(wb_prop["proposals"].as_array().unwrap().len(), 1);

    let (code, approved) = http_req(addr, "POST", "/api/v1/proposals/prop-1/approve", "{}").await;
    assert_eq!(code, 200);
    assert_eq!(approved["ok"], true);
    assert!(approved["workbench"]["proposals"].as_array().unwrap().is_empty());

    engine
        .db
        .insert_proposal(&AgentProposalRow {
            id: "prop-2".into(),
            agent: "codex".into(),
            action: "enable".into(),
            target_id: "codegraph".into(),
            summary: "Re-enable".into(),
            delta_tokens: 450,
            payload_json: r#"{"action":"enable","server":"codegraph"}"#.into(),
            status: "pending".into(),
            created_at: format!("{now_epoch}"),
        })
        .unwrap();

    let (code, rejected) = http_req(addr, "POST", "/api/v1/proposals/prop-2/reject", "{}").await;
    assert_eq!(code, 200);
    assert_eq!(rejected["ok"], true);
    assert!(rejected["workbench"]["proposals"].as_array().unwrap().is_empty());

    let _ = std::fs::remove_dir_all(&tmp);
}
