use anyhow::{anyhow, Context, Result};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use toml_edit::{DocumentMut, Item, Table};

/// Recursively sort JSON object keys so hashing is 100% deterministic regardless of key order.
fn canonicalize_json(v: &Value) -> Value {
    match v {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut sorted = Map::new();
            for k in keys {
                sorted.insert(k.clone(), canonicalize_json(&map[k]));
            }
            Value::Object(sorted)
        }
        Value::Array(arr) => Value::Array(arr.iter().map(canonicalize_json).collect()),
        other => other.clone(),
    }
}

pub fn canonical_json_value_hash(v: &Value) -> String {
    let canon = canonicalize_json(v);
    let s = serde_json::to_string(&canon).unwrap_or_default();
    hex::encode(Sha256::digest(s.as_bytes()))
}

pub fn canonical_json_key_hash(raw_json: &str, key: &str) -> Result<String> {
    let val: Value = serde_json::from_str(raw_json).context("invalid JSON")?;
    let sub = val.get(key).cloned().unwrap_or(Value::Null);
    Ok(canonical_json_value_hash(&sub))
}

/// Lossless surgical patch of a single top-level key in a JSON file.
/// Preserves all other keys and their insertion order (via serde_json preserve_order).
/// Returns (new_text, changed). If owned key already matches desired, returns changed=false (0-write idempotent).
pub fn patch_json_top_key(existing: &str, key: &str, desired_val: &Value) -> Result<(String, bool)> {
    let trailing_nl = existing.is_empty() || existing.ends_with('\n');
    let mut root: Value = if existing.trim().is_empty() {
        Value::Object(Map::new())
    } else {
        serde_json::from_str(existing).context("failed parsing existing JSON for surgical patch")?
    };

    let obj = root
        .as_object_mut()
        .ok_or_else(|| anyhow!("expected top-level JSON object"))?;

    if let Some(cur) = obj.get(key) {
        if canonical_json_value_hash(cur) == canonical_json_value_hash(desired_val) {
            return Ok((existing.to_string(), false));
        }
    }

    obj.insert(key.to_string(), desired_val.clone());
    let mut rendered = serde_json::to_string_pretty(&root)?;
    if trailing_nl {
        rendered.push('\n');
    }
    Ok((rendered, true))
}

/// Convert a TOML item into canonical JSON value for deterministic subtree hashing.
fn toml_value_to_json(val: &toml::Value) -> Value {
    match val {
        toml::Value::String(s) => Value::String(s.clone()),
        toml::Value::Integer(i) => Value::Number((*i).into()),
        toml::Value::Float(f) => serde_json::Number::from_f64(*f)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        toml::Value::Boolean(b) => Value::Bool(*b),
        toml::Value::Datetime(dt) => Value::String(dt.to_string()),
        toml::Value::Array(arr) => Value::Array(arr.iter().map(toml_value_to_json).collect()),
        toml::Value::Table(tbl) => {
            let mut m = Map::new();
            for (k, v) in tbl {
                m.insert(k.clone(), toml_value_to_json(v));
            }
            Value::Object(m)
        }
    }
}

pub fn canonical_toml_table_hash(raw_toml: &str, table_key: &str) -> Result<String> {
    let parsed: toml::Value = toml::from_str(raw_toml).context("invalid TOML")?;
    let sub = parsed
        .get(table_key)
        .map(toml_value_to_json)
        .unwrap_or(Value::Object(Map::new()));
    Ok(canonical_json_value_hash(&sub))
}

fn json_to_toml_edit_value(v: &Value) -> Option<toml_edit::Value> {
    match v {
        Value::String(s) => Some(toml_edit::Value::from(s.as_str())),
        Value::Bool(b) => Some(toml_edit::Value::from(*b)),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Some(toml_edit::Value::from(i))
            } else {
                n.as_f64().map(toml_edit::Value::from)
            }
        }
        Value::Array(arr) => {
            let mut a = toml_edit::Array::new();
            for item in arr {
                if let Some(tv) = json_to_toml_edit_value(item) {
                    a.push(tv);
                }
            }
            Some(toml_edit::Value::Array(a))
        }
        Value::Object(map) => {
            let mut tbl = toml_edit::InlineTable::new();
            for (k, val) in map {
                if let Some(tv) = json_to_toml_edit_value(val) {
                    tbl.insert(k, tv);
                }
            }
            Some(toml_edit::Value::InlineTable(tbl))
        }
        Value::Null => None,
    }
}

/// Build a clean `toml_edit::Table` (with implicit parent header so subtables render as `[mcp_servers.<name>]`)
/// from a JSON object representing `{ server_name: { ... } }`.
pub fn json_map_to_toml_table(desired_obj: &Map<String, Value>) -> Table {
    let mut parent = Table::new();
    parent.set_implicit(true);
    for (srv_name, srv_val) in desired_obj {
        if let Value::Object(fields) = srv_val {
            let mut sub = Table::new();
            for (fk, fv) in fields {
                if let Some(tv) = json_to_toml_edit_value(fv) {
                    sub.insert(fk, Item::Value(tv));
                }
            }
            parent.insert(srv_name, Item::Table(sub));
        }
    }
    parent
}

/// Lossless CST surgical patch of a single table (e.g. `mcp_servers`) in a TOML file using `toml_edit`.
/// Preserves 100% of comments (`# magpie: ...`), blank lines, key ordering, and all non-owned tables
/// (`[model_providers.*]`, `[projects.*]`, `[tui]`, `[hooks.state.*]`, etc.).
pub fn patch_toml_table(existing: &str, table_key: &str, desired_json: &Value) -> Result<(String, bool)> {
    let desired_hash = canonical_json_value_hash(desired_json);
    if !existing.trim().is_empty() {
        if let Ok(cur_hash) = canonical_toml_table_hash(existing, table_key) {
            if cur_hash == desired_hash {
                return Ok((existing.to_string(), false));
            }
        }
    }

    let mut doc: DocumentMut = if existing.trim().is_empty() {
        DocumentMut::new()
    } else {
        existing
            .parse::<DocumentMut>()
            .context("failed parsing existing TOML with toml_edit")?
    };

    let desired_map = desired_json
        .as_object()
        .ok_or_else(|| anyhow!("expected JSON object for TOML table {}", table_key))?;

    if desired_map.is_empty() {
        doc.remove(table_key);
    } else {
        let new_table = json_map_to_toml_table(desired_map);
        doc.insert(table_key, Item::Table(new_table));
    }

    let mut rendered = doc.to_string();
    if !rendered.ends_with('\n') && !rendered.is_empty() {
        rendered.push('\n');
    }
    Ok((rendered, true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn toml_surgical_patch_preserves_magpie_comments_and_runtime_tables() {
        let orig = r#"# magpie: Codex on magpie's local gateway
model_provider = "magpie"
model = "ccs-room/gpt-6.2-sol"

[tui]
sidebar_width_percent = 40

[mcp_servers.old_srv]
command = "old"

[projects."/home/alice/work"]
trust_level = "trusted"
"#;
        let desired = json!({
            "codegraph": {
                "command": "/home/alice/.local/bin/codegraph-server",
                "args": ["--graph-only"]
            }
        });
        let (patched, changed) = patch_toml_table(orig, "mcp_servers", &desired).unwrap();
        assert!(changed);
        assert!(patched.contains("# magpie: Codex on magpie's local gateway"));
        assert!(patched.contains(r#"model = "ccs-room/gpt-6.2-sol""#));
        assert!(patched.contains(r#"[projects."/home/alice/work"]"#));
        assert!(patched.contains("[mcp_servers.codegraph]"));
        assert!(!patched.contains("[mcp_servers.old_srv]"));

        // Second patch must be 100% idempotent no-op
        let (patched2, changed2) = patch_toml_table(&patched, "mcp_servers", &desired).unwrap();
        assert!(!changed2);
        assert_eq!(patched, patched2);
    }
}
