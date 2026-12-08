use axum::{routing::get, Json, Router};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use plinth_adapters::ProjectionEngine;
use plinth_core::{DriftMode, EnvManifest, McpServerSpec, ProfileSpec};
use plinth_guard::start_drift_guard;
use plinth_server::{build_router, AppState};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

fn base_mcp_spec(cmd: &str, args: Vec<&str>) -> McpServerSpec {
    McpServerSpec {
        enabled: true,
        transport: None,
        command: Some(cmd.into()),
        args: args.into_iter().map(String::from).collect(),
        cwd: None,
        url: None,
        headers: BTreeMap::new(),
        timeout_secs: None,
        env: BTreeMap::new(),
        env_vars: vec![],
        enabled_tools: vec![],
        disabled_tools: vec![],
        harnesses: vec![
            "claude".into(),
            "codex".into(),
            "antigravity".into(),
            "omp".into(),
        ],
    }
}

async fn http_req(addr: std::net::SocketAddr, method: &str, path: &str, body: &str) -> (u16, Value) {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let req = if body.is_empty() && matches!(method, "GET" | "DELETE") {
        format!(
            "{} {} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
            method, path
        )
    } else {
        format!(
            "{} {} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            method,
            path,
            body.len(),
            body
        )
    };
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
    let resp_body = resp.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
    let json_val =
        serde_json::from_str(resp_body).unwrap_or_else(|_| json!({ "raw": resp_body }));
    (status, json_val)
}

async fn spawn_test_server(
    home: &Path,
    manifest: EnvManifest,
) -> (std::net::SocketAddr, Arc<AppState>, tokio::task::JoinHandle<()>) {
    let data = home.join(".plinth");
    let manifest_path = data.join("env.toml");
    manifest.save(&manifest_path).unwrap();

    let engine = Arc::new(ProjectionEngine::new(home.to_path_buf(), &data).unwrap());
    engine.apply(&manifest, "init").unwrap();
    let guard = start_drift_guard(engine.clone(), manifest.clone()).unwrap();

    let state = Arc::new(AppState {
        engine,
        manifest_path,
        manifest: Mutex::new(manifest),
        guard,
    });

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = build_router(state.clone());
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (addr, state, handle)
}

async fn spawn_mock_catalog_server() -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
    let catalog = json!({
        "items": [
            {
                "id": "pinned-mcp",
                "name": "Pinned Remote MCP",
                "kind": "mcp",
                "domain": "engineering",
                "summary": "Pinned remote stdio server",
                "transport": "stdio",
                "command": "npx",
                "args": ["-y", "@acme/pinned-mcp@1.2.3"],
                "tags": ["pinned", "remote"]
            },
            {
                "id": "unpinned-latest",
                "name": "Unpinned Latest MCP",
                "kind": "mcp",
                "domain": "ops",
                "summary": "Unpinned latest remote stdio server",
                "transport": "stdio",
                "command": "npx",
                "args": ["-y", "@acme/unpinned-mcp@latest"],
                "tags": ["unpinned"]
            }
        ]
    });
    let app = Router::new().route(
        "/catalog.json",
        get(move || {
            let payload = catalog.clone();
            async move { Json(payload) }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (addr, handle)
}

fn validate_against_schema_node(
    root: &Value,
    schema: &Value,
    val: &Value,
    path: &str,
) -> Result<(), String> {
    if let Some(ref_str) = schema.get("$ref").and_then(|v| v.as_str()) {
        let def_name = ref_str
            .strip_prefix("#/$defs/")
            .ok_or_else(|| format!("unsupported $ref {} at {}", ref_str, path))?;
        let target = &root["$defs"][def_name];
        if target.is_null() {
            return Err(format!("missing $defs/{} referenced at {}", def_name, path));
        }
        return validate_against_schema_node(root, target, val, path);
    }

    if let Some(any_of) = schema.get("anyOf").and_then(|v| v.as_array()) {
        if any_of
            .iter()
            .any(|sub| validate_against_schema_node(root, sub, val, path).is_ok())
        {
            return Ok(());
        }
        return Err(format!("value {} at {} failed anyOf {:?}", val, path, any_of));
    }

    if let Some(expected_const) = schema.get("const") {
        if val != expected_const {
            return Err(format!(
                "const mismatch at {}: expected {}, got {}",
                path, expected_const, val
            ));
        }
    }

    if let Some(enum_vals) = schema.get("enum").and_then(|v| v.as_array()) {
        if !enum_vals.contains(val) {
            return Err(format!(
                "enum mismatch at {}: {} not in {:?}",
                path, val, enum_vals
            ));
        }
    }

    if let Some(ty) = schema.get("type") {
        let allowed: Vec<&str> = match ty {
            Value::String(s) => vec![s.as_str()],
            Value::Array(arr) => arr.iter().filter_map(|x| x.as_str()).collect(),
            _ => vec![],
        };
        let actual_ty = match val {
            Value::Null => "null",
            Value::Bool(_) => "boolean",
            Value::Number(n) if n.is_i64() || n.is_u64() => {
                if allowed.contains(&"integer") {
                    "integer"
                } else {
                    "number"
                }
            }
            Value::Number(_) => "number",
            Value::String(_) => "string",
            Value::Array(_) => "array",
            Value::Object(_) => "object",
        };
        if !allowed.contains(&actual_ty) {
            return Err(format!(
                "type mismatch at {}: expected {:?}, got {} ({})",
                path, allowed, actual_ty, val
            ));
        }
    }

    if let Some(num) = val.as_i64() {
        if let Some(min) = schema.get("minimum").and_then(|v| v.as_i64()) {
            if num < min {
                return Err(format!("minimum violation at {}: {} < {}", path, num, min));
            }
        }
        if let Some(max) = schema.get("maximum").and_then(|v| v.as_i64()) {
            if num > max {
                return Err(format!("maximum violation at {}: {} > {}", path, num, max));
            }
        }
    }

    if let Some(obj) = val.as_object() {
        if let Some(req) = schema.get("required").and_then(|v| v.as_array()) {
            for k in req {
                let key = k.as_str().unwrap();
                if !obj.contains_key(key) {
                    return Err(format!("missing required property `{}` at {}", key, path));
                }
            }
        }
        if let Some(props) = schema.get("properties").and_then(|v| v.as_object()) {
            for (k, v) in obj {
                if let Some(prop_schema) = props.get(k) {
                    validate_against_schema_node(root, prop_schema, v, &format!("{}.{}", path, k))?;
                }
            }
        }
    }

    if let Some(arr) = val.as_array() {
        if let Some(item_schema) = schema.get("items") {
            for (idx, item) in arr.iter().enumerate() {
                validate_against_schema_node(root, item_schema, item, &format!("{}[{}]", path, idx))?;
            }
        }
    }

    Ok(())
}

fn validate_against_api_v1_schema(def_name: &str, val: &Value) {
    let schema: Value =
        serde_json::from_str(include_str!("../../../docs/api-v1.schema.json")).unwrap();
    let def = &schema["$defs"][def_name];
    assert!(!def.is_null(), "missing schema def {}", def_name);
    if let Err(err) = validate_against_schema_node(&schema, def, val, def_name) {
        panic!("API v1 schema validation failed: {}", err);
    }
}

fn assert_valid_command_response(val: &Value, expected_command: &str) {
    assert_eq!(val["ok"], json!(true), "expected ok=true in {}", val);
    assert_eq!(val["command"], json!(expected_command), "unexpected command in {}", val);
    assert!(
        val["message"].as_str().map(|s| !s.is_empty()).unwrap_or(false),
        "expected non-empty message in {}",
        val
    );
    assert!(
        val.as_object().unwrap().contains_key("snapshot_id"),
        "CommandResponse must include snapshot_id key: {}",
        val
    );
    assert_eq!(val["workbench"]["version"], json!(1));
    validate_against_api_v1_schema("CommandResponse", val);
    serde_json::from_value::<plinth_server::v1::CommandResponse>(val.clone())
        .expect("CommandResponse must deserialize cleanly into v1::CommandResponse");
}

#[tokio::test]
async fn iter15_api_v1_workbench_equipment_sets_sources_diagnostics_and_rollback_contract() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().to_path_buf();
    let data = home.join(".plinth");
    let manifest_path = data.join("env.toml");

    // Seed local skill on disk
    let skill_dir = home.join(".agents/skills/local-skill");
    fs::create_dir_all(&skill_dir).unwrap();
    fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: local-skill\ndescription: Local helper skill for API v1 contract verification.\n---\n\n# local-skill\n",
    )
    .unwrap();

    let mut m = EnvManifest::default();
    m.drift.mode = DriftMode::AutoHeal;
    m.drift.debounce_ms = 20;
    m.agent_api.protected_mcps = vec!["plinth".into()];
    m.mcp_servers
        .insert("plinth".into(), base_mcp_spec("/usr/bin/echo", vec!["plinth"]));
    let mut sealed_spec = base_mcp_spec("/usr/bin/echo", vec!["sealed", "--graph-only"]);
    sealed_spec.disabled_tools = vec!["danger_op".into()];
    m.mcp_servers.insert("sealed_srv".into(), sealed_spec);
    m.profiles.insert(
        "minimal".into(),
        ProfileSpec {
            description: Some("Minimal profile with plinth only".into()),
            inherit_global_mcp: false,
            mcp_servers: Some(vec!["plinth".into()]),
            ..Default::default()
        },
    );
    m.profiles.insert(
        "fullstack_dev".into(),
        ProfileSpec {
            description: Some("User profile sharing blueprint id for dedup verification".into()),
            inherit_global_mcp: true,
            ..Default::default()
        },
    );

    let (addr, state, srv) = spawn_test_server(&home, m).await;
    let (mock_addr, mock_srv) = spawn_mock_catalog_server().await;

    // 1. GET /api/v1/workbench: version=1, unified equipment (MCP + Skill, 0 dups), unified sets, guard, weight, sources
    let (code, wb) = http_req(addr, "GET", "/api/v1/workbench", "").await;
    assert_eq!(code, 200, "GET /api/v1/workbench failed: {}", wb);
    assert_eq!(wb["version"], json!(1));
    assert_eq!(wb["active_set_id"], json!("default"));
    validate_against_api_v1_schema("WorkbenchState", &wb);
    serde_json::from_value::<plinth_server::v1::WorkbenchState>(wb.clone())
        .expect("WorkbenchState must match v1 schema");

    let eq = wb["equipment"].as_array().unwrap();
    let mut eq_keys = HashSet::new();
    for item in eq {
        let kind = item["kind"].as_str().unwrap().to_string();
        let id = item["id"].as_str().unwrap().to_string();
        assert!(
            eq_keys.insert((kind.clone(), id.clone())),
            "duplicate equipment ({}, {})",
            kind,
            id
        );
    }
    assert!(eq_keys.contains(&("mcp".into(), "plinth".into())));
    assert!(eq_keys.contains(&("mcp".into(), "sealed_srv".into())));
    assert!(eq_keys.contains(&("mcp".into(), "context7".into())));
    assert!(eq_keys.contains(&("skill".into(), "local-skill".into())));
    assert!(eq_keys.contains(&("skill".into(), "code-review".into())));

    let plinth_item = eq.iter().find(|e| e["id"] == "plinth").unwrap();
    assert_eq!(plinth_item["locked"], json!(true));
    assert!(plinth_item["effects"]
        .as_array()
        .unwrap()
        .contains(&json!("locked")));

    let sealed_item = eq.iter().find(|e| e["id"] == "sealed_srv").unwrap();
    assert!(sealed_item["seal_detail"].as_str().is_some());
    assert!(sealed_item["effects"]
        .as_array()
        .unwrap()
        .contains(&json!("sealed")));

    let local_skill_item = eq
        .iter()
        .find(|e| e["kind"] == "skill" && e["id"] == "local-skill")
        .unwrap();
    assert_eq!(local_skill_item["ownership"], json!("equipped"));
    assert_eq!(local_skill_item["health_status"], json!("unprobed"));
    assert!(local_skill_item["path"].as_str().unwrap().ends_with("SKILL.md"));

    let sets = wb["sets"].as_array().unwrap();
    let mut set_ids = HashSet::new();
    for s in sets {
        let sid = s["id"].as_str().unwrap().to_string();
        assert!(set_ids.insert(sid.clone()), "duplicate set id `{}`", sid);
    }
    assert!(sets
        .iter()
        .any(|s| s["id"] == "fullstack_dev" && s["origin"] == "profile"));
    assert!(sets
        .iter()
        .any(|s| s["id"] == "default" && s["origin"] == "profile" && s["active"] == true));
    assert!(sets
        .iter()
        .any(|s| s["id"] == "minimal" && s["origin"] == "profile"));
    assert!(sets
        .iter()
        .any(|s| s["id"] == "lean_daily" && s["origin"] == "blueprint" && s["domain"] == "ops"));

    assert_eq!(wb["guard"]["running"], json!(true));
    assert_eq!(wb["guard"]["paused"], json!(false));
    assert_eq!(wb["guard"]["mode"], json!("auto_heal"));
    assert_eq!(wb["weight"]["equipped_mcps"], json!(2));
    assert_eq!(wb["weight"]["equipped_skills"], json!(1));
    assert!(wb["sources"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["id"] == "builtin-armory" && s["status"] == "builtin"));

    // 2. POST /api/v1/sources upserts remote http_json source and fetches catalog immediately (refresh=true)
    let src_url = format!("http://{}/catalog.json", mock_addr);
    let (code, src_resp) = http_req(
        addr,
        "POST",
        "/api/v1/sources",
        &json!({
            "id": "acme-remote",
            "name": "Acme Remote",
            "kind": "http_json",
            "url": src_url,
            "enabled": true
        })
        .to_string(),
    )
    .await;
    assert_eq!(code, 200, "POST /api/v1/sources failed: {}", src_resp);
    assert_valid_command_response(&src_resp, "sources.upsert");

    let remote_src = src_resp["workbench"]["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "acme-remote")
        .expect("acme-remote source missing");
    assert_eq!(remote_src["status"], json!("online"));
    assert_eq!(remote_src["item_count"], json!(2));

    let unpinned_item = src_resp["workbench"]["equipment"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["id"] == "unpinned-latest")
        .expect("unpinned-latest missing from refreshed workbench");
    assert_eq!(unpinned_item["ownership"], json!("remote"));
    assert_eq!(unpinned_item["supply_chain"]["pinned"], json!(false));
    assert!(unpinned_item["effects"]
        .as_array()
        .unwrap()
        .contains(&json!("unpinned")));

    // 3. Unpinned rejection (400) -> allow_unpinned: true override (200)
    let (code, reject_resp) = http_req(
        addr,
        "POST",
        "/api/v1/equipment/unpinned-latest",
        r#"{"action":"equip"}"#,
    )
    .await;
    assert_eq!(code, 400, "expected 400 for unpinned equip: {}", reject_resp);

    let (code, allow_resp) = http_req(
        addr,
        "POST",
        "/api/v1/equipment/unpinned-latest",
        r#"{"action":"equip","allow_unpinned":true}"#,
    )
    .await;
    assert_eq!(code, 200, "expected 200 with allow_unpinned=true: {}", allow_resp);
    assert_valid_command_response(&allow_resp, "equipment.equip");
    let equipped_unpinned = allow_resp["workbench"]["equipment"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["id"] == "unpinned-latest")
        .unwrap();
    assert_eq!(equipped_unpinned["ownership"], json!("equipped"));
    assert_eq!(equipped_unpinned["supply_chain"]["pinned"], json!(false));
    assert!(equipped_unpinned["effects"]
        .as_array()
        .unwrap()
        .contains(&json!("unpinned")));

    // 4. Protected MCP stash rejected with 400
    let (code, prot_resp) = http_req(
        addr,
        "POST",
        "/api/v1/equipment/plinth",
        r#"{"action":"stash"}"#,
    )
    .await;
    assert_eq!(code, 400, "expected 400 stashing protected MCP: {}", prot_resp);

    // 5. Equipment equip / stash / unseal / toggle_hotbar on MCP and Skill
    let (code, eq_c7) = http_req(
        addr,
        "POST",
        "/api/v1/equipment/context7",
        r#"{"action":"equip"}"#,
    )
    .await;
    assert_eq!(code, 200, "equip context7 failed: {}", eq_c7);
    assert_valid_command_response(&eq_c7, "equipment.equip");
    let c7 = eq_c7["workbench"]["equipment"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["id"] == "context7")
        .unwrap();
    assert_eq!(c7["ownership"], json!("equipped"));

    let (code, st_c7) = http_req(
        addr,
        "POST",
        "/api/v1/equipment/context7",
        r#"{"action":"stash"}"#,
    )
    .await;
    assert_eq!(code, 200);
    assert_valid_command_response(&st_c7, "equipment.stash");
    let c7 = st_c7["workbench"]["equipment"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["id"] == "context7")
        .unwrap();
    assert_eq!(c7["ownership"], json!("stashed"));

    let (code, unseal_resp) = http_req(
        addr,
        "POST",
        "/api/v1/equipment/sealed_srv",
        r#"{"action":"unseal"}"#,
    )
    .await;
    assert_eq!(code, 200, "unseal failed: {}", unseal_resp);
    assert_valid_command_response(&unseal_resp, "equipment.unseal");
    let unsealed = unseal_resp["workbench"]["equipment"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["id"] == "sealed_srv")
        .unwrap();
    assert_eq!(unsealed["seal_detail"], Value::Null);
    assert!(!unsealed["effects"]
        .as_array()
        .unwrap()
        .contains(&json!("sealed")));

    let (code, hb_resp) = http_req(
        addr,
        "POST",
        "/api/v1/equipment/sealed_srv",
        r#"{"action":"toggle_hotbar"}"#,
    )
    .await;
    assert_eq!(code, 200);
    assert_valid_command_response(&hb_resp, "equipment.toggle_hotbar");
    assert!(hb_resp["workbench"]["gateway"]["hotbar"]
        .as_array()
        .unwrap()
        .contains(&json!("sealed_srv")));

    // Local skill stash & re-equip
    let (code, sk_stash) = http_req(
        addr,
        "POST",
        "/api/v1/equipment/local-skill",
        r#"{"action":"stash"}"#,
    )
    .await;
    assert_eq!(code, 200, "local-skill stash failed: {}", sk_stash);
    assert_valid_command_response(&sk_stash, "equipment.stash");
    assert_eq!(sk_stash["workbench"]["weight"]["stashed_skills"], json!(1));
    assert_eq!(sk_stash["workbench"]["weight"]["equipped_skills"], json!(0));

    let (code, sk_equip) = http_req(
        addr,
        "POST",
        "/api/v1/equipment/local-skill",
        r#"{"action":"equip"}"#,
    )
    .await;
    assert_eq!(code, 200, "local-skill equip failed: {}", sk_equip);
    assert_valid_command_response(&sk_equip, "equipment.equip");
    assert_eq!(sk_equip["workbench"]["weight"]["equipped_skills"], json!(1));

    // Remote skill equip installs SKILL.md to disk, and remote pinned MCP can be stashed directly
    let (code, rem_sk_equip) = http_req(
        addr,
        "POST",
        "/api/v1/equipment/code-review",
        r#"{"action":"equip"}"#,
    )
    .await;
    assert_eq!(code, 200, "remote skill equip failed: {}", rem_sk_equip);
    assert_valid_command_response(&rem_sk_equip, "equipment.equip");
    assert!(home.join(".agents/skills/code-review/SKILL.md").is_file());
    let cr_item = rem_sk_equip["workbench"]["equipment"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["kind"] == "skill" && e["id"] == "code-review")
        .unwrap();
    assert_eq!(cr_item["ownership"], json!("equipped"));

    let (code, rem_stash) = http_req(
        addr,
        "POST",
        "/api/v1/equipment/pinned-mcp",
        r#"{"action":"stash"}"#,
    )
    .await;
    assert_eq!(code, 200, "remote pinned-mcp stash failed: {}", rem_stash);
    assert_valid_command_response(&rem_stash, "equipment.stash");
    let pm = rem_stash["workbench"]["equipment"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["id"] == "pinned-mcp")
        .unwrap();
    assert_eq!(pm["ownership"], json!("stashed"));

    // 6. DELETE /api/v1/sources/{id}
    let (code, del_src) = http_req(addr, "DELETE", "/api/v1/sources/acme-remote", "").await;
    assert_eq!(code, 200, "DELETE /api/v1/sources failed: {}", del_src);
    assert_valid_command_response(&del_src, "sources.delete");
    assert!(!del_src["workbench"]["sources"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["id"] == "acme-remote"));

    // 7. POST /api/v1/sets/{id}/apply for BOTH profile AND blueprint
    let (code, prof_resp) = http_req(addr, "POST", "/api/v1/sets/minimal/apply", "{}").await;
    assert_eq!(code, 200, "profile set apply failed: {}", prof_resp);
    assert_valid_command_response(&prof_resp, "sets.apply");
    assert_eq!(prof_resp["workbench"]["active_set_id"], json!("minimal"));
    assert!(prof_resp["workbench"]["sets"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["id"] == "minimal" && s["active"] == true));

    let (code, bp_resp) = http_req(addr, "POST", "/api/v1/sets/lean_daily/apply", "{}").await;
    assert_eq!(code, 200, "blueprint set apply failed: {}", bp_resp);
    assert_valid_command_response(&bp_resp, "sets.apply");
    let lean_set = bp_resp["workbench"]["sets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "lean_daily")
        .unwrap();
    assert_eq!(lean_set["active"], json!(true));
    assert_eq!(lean_set["match_pct"], json!(100));

    // 8. POST /api/v1/gateway + rollback verification (atomic env.toml + .claude.json restore)
    let env_before_gw = fs::read(&manifest_path).unwrap();
    let claude_before_gw = fs::read(home.join(".claude.json")).unwrap();

    let (code, gw_resp) = http_req(
        addr,
        "POST",
        "/api/v1/gateway",
        r#"{"enabled":true,"hotbar":["context7"],"default_lease_ttl_secs":900}"#,
    )
    .await;
    assert_eq!(code, 200, "POST /api/v1/gateway failed: {}", gw_resp);
    assert_valid_command_response(&gw_resp, "gateway.update");
    assert_eq!(gw_resp["workbench"]["gateway"]["enabled"], json!(true));
    assert_eq!(gw_resp["workbench"]["gateway"]["hotbar"], json!(["context7"]));
    assert_eq!(
        gw_resp["workbench"]["gateway"]["default_lease_ttl_secs"],
        json!(900)
    );
    let gw_snap_id = gw_resp["snapshot_id"].as_str().unwrap().to_string();

    // Dry-run rollback keeps mutated files intact
    let (code, rb_dry) = http_req(
        addr,
        "POST",
        "/api/v1/generations/rollback",
        &json!({ "snapshot_id": gw_snap_id, "dry_run": true }).to_string(),
    )
    .await;
    assert_eq!(code, 200);
    assert_valid_command_response(&rb_dry, "generations.rollback");
    assert_eq!(rb_dry["workbench"]["gateway"]["enabled"], json!(true));

    // Real rollback atomically restores env.toml AND .claude.json
    let (code, rb_real) = http_req(
        addr,
        "POST",
        "/api/v1/generations/rollback",
        &json!({ "snapshot_id": gw_snap_id, "dry_run": false }).to_string(),
    )
    .await;
    assert_eq!(code, 200, "rollback failed: {}", rb_real);
    assert_valid_command_response(&rb_real, "generations.rollback");
    assert_eq!(rb_real["workbench"]["gateway"]["enabled"], json!(false));
    assert_eq!(fs::read(&manifest_path).unwrap(), env_before_gw);
    assert_eq!(fs::read(home.join(".claude.json")).unwrap(), claude_before_gw);

    // 9. GET /api/v1/diagnostics + GET /api/v1/generations/{id}/diff + PUT /api/v1/manifest/toml
    let (code, diag) = http_req(addr, "GET", "/api/v1/diagnostics", "").await;
    assert_eq!(code, 200, "GET /api/v1/diagnostics failed: {}", diag);
    serde_json::from_value::<plinth_server::v1::DiagnosticsState>(diag.clone())
        .expect("DiagnosticsState must match v1 schema");
    assert!(diag["generations"]
        .as_array()
        .unwrap()
        .iter()
        .any(|g| g["id"] == gw_snap_id && g["has_manifest_toml"] == true));
    assert!(diag["doctor"]["checks"].as_array().unwrap().len() >= 1);
    assert!(diag["audit"]["findings"].is_array());
    assert!(diag["manifest_toml"].as_str().unwrap().contains("version"));

    let (code, diff_arr) = http_req(
        addr,
        "GET",
        &format!("/api/v1/generations/{}/diff", gw_snap_id),
        "",
    )
    .await;
    assert_eq!(code, 200);
    assert!(diff_arr.is_array());

    // Invalid TOML -> 400
    let (code, _) = http_req(
        addr,
        "PUT",
        "/api/v1/manifest/toml",
        r#"{"toml":"broken = [toml"}"#,
    )
    .await;
    assert_eq!(code, 400);

    // Valid TOML with apply=false saves env.toml without creating snapshot
    let cur_toml = diag["manifest_toml"].as_str().unwrap();
    let draft_toml = cur_toml.replacen("max_startup_tokens = 12000", "max_startup_tokens = 14000", 1);
    let (code, put_no_apply) = http_req(
        addr,
        "PUT",
        "/api/v1/manifest/toml",
        &json!({ "toml": draft_toml, "apply": false }).to_string(),
    )
    .await;
    assert_eq!(code, 200, "PUT /api/v1/manifest/toml apply=false failed: {}", put_no_apply);
    assert_valid_command_response(&put_no_apply, "manifest.toml");
    assert_eq!(put_no_apply["snapshot_id"], Value::Null);
    assert_eq!(put_no_apply["workbench"]["weight"]["max_tokens"], json!(14000));

    // Valid TOML with apply=true
    let updated_toml = cur_toml.replacen("max_startup_tokens = 12000", "max_startup_tokens = 16000", 1);
    let (code, put_resp) = http_req(
        addr,
        "PUT",
        "/api/v1/manifest/toml",
        &json!({ "toml": updated_toml, "apply": true }).to_string(),
    )
    .await;
    assert_eq!(code, 200, "PUT /api/v1/manifest/toml failed: {}", put_resp);
    assert_valid_command_response(&put_resp, "manifest.toml");
    assert_eq!(put_resp["workbench"]["weight"]["max_tokens"], json!(16000));

    // POST /api/v1/apply + POST /api/v1/generations/gc
    let (code, apply_resp) = http_req(addr, "POST", "/api/v1/apply", "{}").await;
    assert_eq!(code, 200);
    assert_valid_command_response(&apply_resp, "apply");

    let (code, gc_resp) = http_req(
        addr,
        "POST",
        "/api/v1/generations/gc",
        r#"{"keep_snapshots":5,"dry_run":true}"#,
    )
    .await;
    assert_eq!(code, 200);
    assert_valid_command_response(&gc_resp, "generations.gc");

    // 10. POST /api/v1/guard/pause + resume + reset_breakers
    let (code, pause_resp) = http_req(
        addr,
        "POST",
        "/api/v1/guard/pause",
        r#"{"duration_secs":120}"#,
    )
    .await;
    assert_eq!(code, 200);
    assert_valid_command_response(&pause_resp, "guard.pause");
    assert_eq!(pause_resp["workbench"]["guard"]["paused"], json!(true));
    assert_eq!(pause_resp["workbench"]["guard"]["running"], json!(false));
    assert!(pause_resp["workbench"]["guard"]["paused_until"].as_str().is_some());

    let (code, resume_resp) = http_req(addr, "POST", "/api/v1/guard/resume", "{}").await;
    assert_eq!(code, 200);
    assert_valid_command_response(&resume_resp, "guard.resume");
    assert_eq!(resume_resp["workbench"]["guard"]["paused"], json!(false));
    assert_eq!(resume_resp["workbench"]["guard"]["running"], json!(true));
    assert_eq!(resume_resp["workbench"]["guard"]["paused_until"], Value::Null);

    let (code, reset_resp) = http_req(addr, "POST", "/api/v1/guard/reset_breakers", "").await;
    assert_eq!(code, 200);
    assert_valid_command_response(&reset_resp, "guard.reset_breakers");

    tokio::time::sleep(Duration::from_millis(250)).await;
    assert_eq!(state.guard.status().total_heals, 0);

    state.guard.stop();
    srv.abort();
    mock_srv.abort();
}
