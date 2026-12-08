use anyhow::{Context, Result};
use chrono::Utc;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotRow {
    pub id: String,
    pub created_at: String,
    pub reason: String,
    pub manifest_hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotFileRow {
    pub target_path: String,
    pub existed: bool,
    pub was_symlink: bool,
    pub symlink_target: Option<String>,
    pub mode: u32,
    pub content: Option<Vec<u8>>,
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManagedResourceRow {
    pub target_path: String,
    pub harness: String,
    pub class: String,
    pub owned_key: Option<String>,
    pub expected_hash: String,
    pub store_path: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditEvent {
    pub id: i64,
    pub ts: String,
    pub event_type: String,
    pub harness: String,
    pub target_path: String,
    pub detail: String,
    pub latency_ms: f64,
    pub healed: bool,
}

fn default_lease_scope_str() -> String {
    "read_only".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionLeaseRow {
    pub id: String,
    pub equipment_id: String,
    pub agent: String,
    pub reason: String,
    pub pin_hotbar: bool,
    #[serde(default = "default_lease_scope_str")]
    pub scope: String,
    pub spec_json: String,
    pub created_at: String,
    pub expires_at: String,
    pub expires_at_epoch: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolTraceRow {
    pub id: i64,
    pub ts: String,
    pub ts_epoch: i64,
    pub server_name: String,
    pub tool_name: String,
    pub was_cold_miss: bool,
    pub in_hotbar: bool,
    pub via_lease: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillTraceRow {
    pub id: i64,
    pub ts: String,
    pub ts_epoch: i64,
    pub skill_name: String,
    pub was_cold_miss: bool,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentProposalRow {
    pub id: String,
    pub agent: String,
    pub action: String,
    pub target_id: String,
    pub summary: String,
    pub delta_tokens: i64,
    pub payload_json: String,
    pub status: String,
    pub created_at: String,
}

#[derive(Clone)]
pub struct StateDb {
    conn: Arc<Mutex<Connection>>,
}

impl StateDb {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)
            .with_context(|| format!("failed opening sqlite db at {}", path.display()))?;
        conn.execute_batch(
            r#"
            PRAGMA busy_timeout = 5000;
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            CREATE TABLE IF NOT EXISTS snapshots (
                id TEXT PRIMARY KEY,
                created_at TEXT NOT NULL,
                reason TEXT NOT NULL,
                manifest_hash TEXT NOT NULL,
                manifest_toml TEXT
            );
            CREATE TABLE IF NOT EXISTS snapshot_files (
                snapshot_id TEXT NOT NULL,
                target_path TEXT NOT NULL,
                existed INTEGER NOT NULL,
                was_symlink INTEGER NOT NULL,
                symlink_target TEXT,
                mode INTEGER NOT NULL,
                content BLOB,
                sha256 TEXT,
                PRIMARY KEY (snapshot_id, target_path)
            );
            CREATE TABLE IF NOT EXISTS managed_resources (
                target_path TEXT PRIMARY KEY,
                harness TEXT NOT NULL,
                class TEXT NOT NULL,
                owned_key TEXT,
                expected_hash TEXT NOT NULL,
                store_path TEXT,
                updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS audit_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                ts TEXT NOT NULL,
                event_type TEXT NOT NULL,
                harness TEXT NOT NULL,
                target_path TEXT NOT NULL,
                detail TEXT NOT NULL,
                latency_ms REAL NOT NULL DEFAULT 0.0,
                healed INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS session_leases (
                id TEXT PRIMARY KEY,
                equipment_id TEXT NOT NULL,
                agent TEXT NOT NULL,
                reason TEXT NOT NULL,
                pin_hotbar INTEGER NOT NULL DEFAULT 0,
                scope TEXT NOT NULL DEFAULT 'read_only',
                spec_json TEXT NOT NULL,
                created_at TEXT NOT NULL,
                expires_at TEXT NOT NULL,
                expires_at_epoch INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS agent_proposals (
                id TEXT PRIMARY KEY,
                agent TEXT NOT NULL,
                action TEXT NOT NULL,
                target_id TEXT NOT NULL,
                summary TEXT NOT NULL,
                delta_tokens INTEGER NOT NULL DEFAULT 0,
                payload_json TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'pending',
                created_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS tool_traces (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                ts TEXT NOT NULL,
                ts_epoch INTEGER NOT NULL,
                server_name TEXT NOT NULL,
                tool_name TEXT NOT NULL,
                was_cold_miss INTEGER NOT NULL DEFAULT 0,
                in_hotbar INTEGER NOT NULL DEFAULT 0,
                via_lease INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_tool_traces_epoch ON tool_traces(ts_epoch);
            CREATE TABLE IF NOT EXISTS skill_traces (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                ts TEXT NOT NULL,
                ts_epoch INTEGER NOT NULL,
                skill_name TEXT NOT NULL,
                was_cold_miss INTEGER NOT NULL DEFAULT 0,
                source TEXT NOT NULL DEFAULT 'hook_read'
            );
            CREATE INDEX IF NOT EXISTS idx_skill_traces_epoch ON skill_traces(ts_epoch);
            "#,
        )?;
        let _ = conn.execute("ALTER TABLE snapshots ADD COLUMN manifest_toml TEXT", []);
        let _ = conn.execute(
            "ALTER TABLE session_leases ADD COLUMN scope TEXT NOT NULL DEFAULT 'read_only'",
            [],
        );
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    pub fn create_snapshot(&self, id: &str, reason: &str, manifest_hash: &str) -> Result<()> {
        self.create_snapshot_with_manifest(id, reason, manifest_hash, None)
    }

    pub fn create_snapshot_with_manifest(
        &self,
        id: &str,
        reason: &str,
        manifest_hash: &str,
        manifest_toml: Option<&str>,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO snapshots (id, created_at, reason, manifest_hash, manifest_toml) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                id,
                Utc::now().to_rfc3339(),
                reason,
                manifest_hash,
                manifest_toml
            ],
        )?;
        Ok(())
    }

    pub fn get_snapshot_manifest(&self, id: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT manifest_toml FROM snapshots WHERE id = ?1")?;
        let mut rows = stmt.query(params![id])?;
        if let Some(row) = rows.next()? {
            Ok(row.get(0)?)
        } else {
            Ok(None)
        }
    }

    pub fn record_snapshot_file(&self, snapshot_id: &str, f: &SnapshotFileRow) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO snapshot_files
             (snapshot_id, target_path, existed, was_symlink, symlink_target, mode, content, sha256)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                snapshot_id,
                f.target_path,
                f.existed as i32,
                f.was_symlink as i32,
                f.symlink_target,
                f.mode as i64,
                f.content,
                f.sha256
            ],
        )?;
        Ok(())
    }

    pub fn list_snapshots(&self, limit: usize) -> Result<Vec<SnapshotRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, created_at, reason, manifest_hash FROM snapshots ORDER BY created_at DESC LIMIT ?1",
        )?;
        let rows = stmt
            .query_map(params![limit as i64], |r| {
                Ok(SnapshotRow {
                    id: r.get(0)?,
                    created_at: r.get(1)?,
                    reason: r.get(2)?,
                    manifest_hash: r.get(3)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Prune snapshots keeping at least `keep_last.max(1)` newest snapshots (I7-09, I7-10).
    pub fn prune_snapshots(&self, keep_last: usize) -> Result<usize> {
        let keep = keep_last.max(1) as i64;
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id FROM snapshots ORDER BY created_at DESC LIMIT -1 OFFSET ?1",
        )?;
        let old_ids: Vec<String> = stmt
            .query_map(params![keep], |r| r.get(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        for id in &old_ids {
            conn.execute("DELETE FROM snapshot_files WHERE snapshot_id = ?1", params![id])?;
            conn.execute("DELETE FROM snapshots WHERE id = ?1", params![id])?;
        }
        Ok(old_ids.len())
    }

    /// Collect all symlink targets referenced by remaining snapshots so CAS GC never deletes live history (I7-12).
    pub fn list_all_snapshot_symlink_targets(&self) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT DISTINCT symlink_target FROM snapshot_files WHERE was_symlink = 1 AND symlink_target IS NOT NULL",
        )?;
        let rows = stmt
            .query_map([], |r| r.get(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn latest_snapshot_id(&self) -> Result<Option<String>> {
        Ok(self.list_snapshots(1)?.into_iter().next().map(|s| s.id))
    }

    pub fn get_snapshot_files(&self, snapshot_id: &str) -> Result<Vec<SnapshotFileRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT target_path, existed, was_symlink, symlink_target, mode, content, sha256
             FROM snapshot_files WHERE snapshot_id = ?1",
        )?;
        let rows = stmt
            .query_map(params![snapshot_id], |r| {
                Ok(SnapshotFileRow {
                    target_path: r.get(0)?,
                    existed: r.get::<_, i32>(1)? != 0,
                    was_symlink: r.get::<_, i32>(2)? != 0,
                    symlink_target: r.get(3)?,
                    mode: r.get::<_, i64>(4)? as u32,
                    content: r.get(5)?,
                    sha256: r.get(6)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn upsert_managed_resource(&self, row: &ManagedResourceRow) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO managed_resources
             (target_path, harness, class, owned_key, expected_hash, store_path, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                row.target_path,
                row.harness,
                row.class,
                row.owned_key,
                row.expected_hash,
                row.store_path,
                row.updated_at
            ],
        )?;
        Ok(())
    }

    pub fn list_managed_resources(&self) -> Result<Vec<ManagedResourceRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT target_path, harness, class, owned_key, expected_hash, store_path, updated_at
             FROM managed_resources ORDER BY harness, target_path",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(ManagedResourceRow {
                    target_path: r.get(0)?,
                    harness: r.get(1)?,
                    class: r.get(2)?,
                    owned_key: r.get(3)?,
                    expected_hash: r.get(4)?,
                    store_path: r.get(5)?,
                    updated_at: r.get(6)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn log_audit(
        &self,
        event_type: &str,
        harness: &str,
        target_path: &str,
        detail: &str,
        latency_ms: f64,
        healed: bool,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO audit_events (ts, event_type, harness, target_path, detail, latency_ms, healed)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                Utc::now().to_rfc3339(),
                event_type,
                harness,
                target_path,
                detail,
                latency_ms,
                healed as i32
            ],
        )?;
        Ok(())
    }

    pub fn list_audit_events(&self, limit: usize) -> Result<Vec<AuditEvent>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, ts, event_type, harness, target_path, detail, latency_ms, healed
             FROM audit_events ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = stmt
            .query_map(params![limit as i64], |r| {
                Ok(AuditEvent {
                    id: r.get(0)?,
                    ts: r.get(1)?,
                    event_type: r.get(2)?,
                    harness: r.get(3)?,
                    target_path: r.get(4)?,
                    detail: r.get(5)?,
                    latency_ms: r.get(6)?,
                    healed: r.get::<_, i32>(7)? != 0,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn upsert_session_lease(&self, row: &SessionLeaseRow) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let scope = if row.scope.trim().is_empty() {
            "read_only"
        } else {
            row.scope.as_str()
        };
        conn.execute(
            "INSERT OR REPLACE INTO session_leases
             (id, equipment_id, agent, reason, pin_hotbar, scope, spec_json, created_at, expires_at, expires_at_epoch)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                row.id,
                row.equipment_id,
                row.agent,
                row.reason,
                if row.pin_hotbar { 1 } else { 0 },
                scope,
                row.spec_json,
                row.created_at,
                row.expires_at,
                row.expires_at_epoch
            ],
        )?;
        Ok(())
    }

    pub fn list_active_leases(&self) -> Result<Vec<SessionLeaseRow>> {
        let now_epoch = Utc::now().timestamp();
        let conn = self.conn.lock().unwrap();
        let _ = conn.execute(
            "DELETE FROM session_leases WHERE expires_at_epoch <= ?1",
            params![now_epoch],
        );
        let mut stmt = conn.prepare(
            "SELECT id, equipment_id, agent, reason, pin_hotbar, scope, spec_json, created_at, expires_at, expires_at_epoch
             FROM session_leases WHERE expires_at_epoch > ?1 ORDER BY expires_at_epoch ASC",
        )?;
        let rows = stmt
            .query_map(params![now_epoch], |r| {
                Ok(SessionLeaseRow {
                    id: r.get(0)?,
                    equipment_id: r.get(1)?,
                    agent: r.get(2)?,
                    reason: r.get(3)?,
                    pin_hotbar: r.get::<_, i32>(4)? != 0,
                    scope: r.get::<_, String>(5).unwrap_or_else(|_| "read_only".to_string()),
                    spec_json: r.get(6)?,
                    created_at: r.get(7)?,
                    expires_at: r.get(8)?,
                    expires_at_epoch: r.get(9)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn get_session_lease(&self, id: &str) -> Result<Option<SessionLeaseRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, equipment_id, agent, reason, pin_hotbar, scope, spec_json, created_at, expires_at, expires_at_epoch
             FROM session_leases WHERE id = ?1",
        )?;
        let mut rows = stmt.query(params![id])?;
        if let Some(r) = rows.next()? {
            Ok(Some(SessionLeaseRow {
                id: r.get(0)?,
                equipment_id: r.get(1)?,
                agent: r.get(2)?,
                reason: r.get(3)?,
                pin_hotbar: r.get::<_, i32>(4)? != 0,
                scope: r.get::<_, String>(5).unwrap_or_else(|_| "read_only".to_string()),
                spec_json: r.get(6)?,
                created_at: r.get(7)?,
                expires_at: r.get(8)?,
                expires_at_epoch: r.get(9)?,
            }))
        } else {
            Ok(None)
        }
    }

    pub fn record_tool_trace(
        &self,
        server_name: &str,
        tool_name: &str,
        was_cold_miss: bool,
        in_hotbar: bool,
        via_lease: bool,
    ) -> Result<()> {
        let now = Utc::now();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO tool_traces
             (ts, ts_epoch, server_name, tool_name, was_cold_miss, in_hotbar, via_lease)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                now.to_rfc3339(),
                now.timestamp(),
                server_name,
                tool_name,
                if was_cold_miss { 1 } else { 0 },
                if in_hotbar { 1 } else { 0 },
                if via_lease { 1 } else { 0 },
            ],
        )?;
        Ok(())
    }

    pub fn query_tool_traces(&self, since_epoch: i64) -> Result<Vec<ToolTraceRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, ts, ts_epoch, server_name, tool_name, was_cold_miss, in_hotbar, via_lease
             FROM tool_traces WHERE ts_epoch >= ?1 ORDER BY id DESC",
        )?;
        let rows = stmt
            .query_map(params![since_epoch], |r| {
                Ok(ToolTraceRow {
                    id: r.get(0)?,
                    ts: r.get(1)?,
                    ts_epoch: r.get(2)?,
                    server_name: r.get(3)?,
                    tool_name: r.get(4)?,
                    was_cold_miss: r.get::<_, i32>(5)? != 0,
                    in_hotbar: r.get::<_, i32>(6)? != 0,
                    via_lease: r.get::<_, i32>(7)? != 0,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn record_skill_trace(
        &self,
        skill_name: &str,
        was_cold_miss: bool,
        source: &str,
    ) -> Result<()> {
        let now = Utc::now();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO skill_traces (ts, ts_epoch, skill_name, was_cold_miss, source)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                now.to_rfc3339(),
                now.timestamp(),
                skill_name,
                if was_cold_miss { 1 } else { 0 },
                source,
            ],
        )?;
        Ok(())
    }

    pub fn query_skill_traces(&self, since_epoch: i64) -> Result<Vec<SkillTraceRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, ts, ts_epoch, skill_name, was_cold_miss, source
             FROM skill_traces WHERE ts_epoch >= ?1 ORDER BY id DESC",
        )?;
        let rows = stmt
            .query_map(params![since_epoch], |r| {
                Ok(SkillTraceRow {
                    id: r.get(0)?,
                    ts: r.get(1)?,
                    ts_epoch: r.get(2)?,
                    skill_name: r.get(3)?,
                    was_cold_miss: r.get::<_, i32>(4)? != 0,
                    source: r.get(5)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn delete_session_lease(&self, id: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let changed = conn.execute("DELETE FROM session_leases WHERE id = ?1", params![id])?;
        Ok(changed > 0)
    }

    pub fn insert_proposal(&self, row: &AgentProposalRow) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO agent_proposals
             (id, agent, action, target_id, summary, delta_tokens, payload_json, status, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                row.id,
                row.agent,
                row.action,
                row.target_id,
                row.summary,
                row.delta_tokens,
                row.payload_json,
                row.status,
                row.created_at
            ],
        )?;
        Ok(())
    }

    pub fn list_pending_proposals(&self) -> Result<Vec<AgentProposalRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, agent, action, target_id, summary, delta_tokens, payload_json, status, created_at
             FROM agent_proposals WHERE status = 'pending' ORDER BY created_at DESC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(AgentProposalRow {
                    id: r.get(0)?,
                    agent: r.get(1)?,
                    action: r.get(2)?,
                    target_id: r.get(3)?,
                    summary: r.get(4)?,
                    delta_tokens: r.get(5)?,
                    payload_json: r.get(6)?,
                    status: r.get(7)?,
                    created_at: r.get(8)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn get_proposal(&self, id: &str) -> Result<Option<AgentProposalRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, agent, action, target_id, summary, delta_tokens, payload_json, status, created_at
             FROM agent_proposals WHERE id = ?1",
        )?;
        let mut rows = stmt.query(params![id])?;
        if let Some(r) = rows.next()? {
            Ok(Some(AgentProposalRow {
                id: r.get(0)?,
                agent: r.get(1)?,
                action: r.get(2)?,
                target_id: r.get(3)?,
                summary: r.get(4)?,
                delta_tokens: r.get(5)?,
                payload_json: r.get(6)?,
                status: r.get(7)?,
                created_at: r.get(8)?,
            }))
        } else {
            Ok(None)
        }
    }

    pub fn update_proposal_status(&self, id: &str, status: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let changed = conn.execute(
            "UPDATE agent_proposals SET status = ?1 WHERE id = ?2",
            params![status, id],
        )?;
        Ok(changed > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_db_migrates_legacy_snapshots_without_manifest_toml_column() {
        let db_path =
            std::env::temp_dir().join(format!("plinth-legacy-{}.db", uuid::Uuid::new_v4()));
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE snapshots (
                    id TEXT PRIMARY KEY,
                    created_at TEXT NOT NULL,
                    reason TEXT NOT NULL,
                    manifest_hash TEXT NOT NULL
                );
                INSERT INTO snapshots (id, created_at, reason, manifest_hash)
                VALUES ('old-1', '2026-01-01T00:00:00Z', 'legacy', 'abc');",
            )
            .unwrap();
        }
        let db = StateDb::open(&db_path).unwrap();
        assert_eq!(db.get_snapshot_manifest("old-1").unwrap(), None);
        db.create_snapshot_with_manifest("new-1", "phase3", "def", Some("version = 1\n"))
            .unwrap();
        assert_eq!(
            db.get_snapshot_manifest("new-1").unwrap().as_deref(),
            Some("version = 1\n")
        );
        drop(db);
        let _ = std::fs::remove_file(&db_path);
    }
}
