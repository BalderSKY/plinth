use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MagpieGatewayInfo {
    pub running: bool,
    pub addr: Option<String>,
    pub pid: Option<u64>,
    pub version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MagpieReport {
    pub detected: bool,
    pub gateway: MagpieGatewayInfo,
    pub applied_harnesses: BTreeMap<String, String>,
    pub library_overlap_warnings: Vec<String>,
}

/// Read-only inspection of ~/.config/magpie to show supply-layer status and detect
/// any ownership collision with `magpie library` (mcp/skills/instructions).
pub fn inspect_magpie(home: &Path) -> MagpieReport {
    let dir = home.join(".config/magpie");
    if !dir.exists() {
        return MagpieReport::default();
    }

    let mut report = MagpieReport {
        detected: true,
        ..Default::default()
    };

    if let Ok(raw) = fs::read_to_string(dir.join("gateway.json")) {
        if let Ok(v) = serde_json::from_str::<Value>(&raw) {
            report.gateway.addr = v.get("addr").and_then(|x| x.as_str()).map(String::from);
            report.gateway.pid = v.get("pid").and_then(|x| x.as_u64());
            report.gateway.version = v.get("version").and_then(|x| x.as_str()).map(String::from);
            if let Some(pid) = report.gateway.pid {
                report.gateway.running = Path::new(&format!("/proc/{}", pid)).exists();
            }
        }
    }

    if let Ok(raw) = fs::read_to_string(dir.join("applied.json")) {
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) {
            for (harness, entry) in map {
                let model = entry
                    .get("fields")
                    .and_then(|f| f.get("model"))
                    .and_then(|m| m.as_str())
                    .unwrap_or("configured")
                    .to_string();
                report.applied_harnesses.insert(harness, model);
            }
        }
    }

    if let Ok(raw) = fs::read_to_string(dir.join("library.json")) {
        if let Ok(v) = serde_json::from_str::<Value>(&raw) {
            if let Some(mcp) = v.get("mcp") {
                if mcp.is_object() && !mcp.as_object().unwrap().is_empty() {
                    report.library_overlap_warnings.push(
                        "magpie library.json has active `mcp` entries — potential ownership collision with Substrate MCP projection".into(),
                    );
                }
            }
            if let Some(skills) = v.get("skills") {
                if !skills.is_null() && skills.as_object().map(|m| !m.is_empty()).unwrap_or(false) {
                    report.library_overlap_warnings.push(
                        "magpie library.json has active `skills` entries — potential ownership collision with Substrate".into(),
                    );
                }
            }
            if let Some(agents) = v
                .get("instructions")
                .and_then(|i| i.get("agents"))
                .and_then(|a| a.as_array())
            {
                if !agents.is_empty() {
                    report.library_overlap_warnings.push(format!(
                        "magpie library.json distributes shared instructions to {} harness(es) — potential collision with Substrate Rules",
                        agents.len()
                    ));
                }
            }
        }
    }

    report
}
