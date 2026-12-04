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
            PRAGMA journal_mode = WAL;
            CREATE TABLE IF NOT EXISTS snapshots (
                id TEXT PRIMARY KEY,
                created_at TEXT NOT NULL,
                reason TEXT NOT NULL,
                manifest_hash TEXT NOT NULL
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
            "#,
        )?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    pub fn create_snapshot(&self, id: &str, reason: &str, manifest_hash: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO snapshots (id, created_at, reason, manifest_hash) VALUES (?1, ?2, ?3, ?4)",
            params![id, Utc::now().to_rfc3339(), reason, manifest_hash],
        )?;
        Ok(())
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
}
