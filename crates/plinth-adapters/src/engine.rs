use crate::harnesses::compile_targets;
use crate::patcher::{
    canonical_json_key_hash, canonical_toml_table_hash, patch_json_top_key, patch_toml_table,
};
use anyhow::{anyhow, Context, Result};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use plinth_core::model::TargetLiveState;
use plinth_core::state::SnapshotFileRow;
use plinth_core::{
    ApplyReport, CasStore, DriftItem, EnvManifest, HarnessStatus, ManagedResourceRow, PatchFormat,
    PlanAction, PlanItem, PlanReport, ProjectedTarget, ResourceClass, RollbackReport, StateDb,
    StatusReport,
};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotDiffEntry {
    pub target_path: String,
    pub status: String, // unchanged | modified | missing | created_since
    pub snapshot_sha: Option<String>,
    pub current_sha: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GcReport {
    pub dry_run: bool,
    pub pruned_snapshots: usize,
    pub removed_blobs: usize,
    pub reclaimed_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SalvageCandidate {
    pub source: String,
    pub path: PathBuf,
    pub valid_syntax: bool,
    pub bytes: usize,
}

pub struct ProjectionEngine {
    pub home: PathBuf,
    pub data_dir: PathBuf,
    pub store: CasStore,
    pub db: StateDb,
}

impl ProjectionEngine {
    pub fn new(home: PathBuf, data_dir: &Path) -> Result<Self> {
        let store = CasStore::new(data_dir.join("store"))?;
        let db = StateDb::open(&data_dir.join("state.db"))?;
        Ok(Self {
            home,
            data_dir: data_dir.to_path_buf(),
            store,
            db,
        })
    }

    pub fn inspect_target(&self, t: &ProjectedTarget) -> (bool, String, String, PlanAction) {
        match t.class {
            ResourceClass::ClassA => {
                let expected_blob = self.store.blob_path(&t.canonical_hash, &t.ext);
                if !t.target_path.exists() && !t.target_path.is_symlink() {
                    return (
                        false,
                        "MISSING".into(),
                        "target does not exist".into(),
                        PlanAction::Create,
                    );
                }
                if !t.target_path.is_symlink() {
                    let actual = fs::read(&t.target_path)
                        .map(|b| CasStore::sha256_bytes(&b))
                        .unwrap_or_else(|_| "UNREADABLE".into());
                    return (
                        false,
                        actual,
                        "regular file instead of immutable CAS symlink".into(),
                        PlanAction::Relink,
                    );
                }
                let Ok(link_target) = fs::read_link(&t.target_path) else {
                    return (false, "BROKEN_LINK".into(), "unreadable symlink".into(), PlanAction::Relink);
                };
                if link_target != expected_blob {
                    let actual = fs::read(&t.target_path)
                        .map(|b| CasStore::sha256_bytes(&b))
                        .unwrap_or_else(|_| "BROKEN_TARGET".into());
                    return (
                        false,
                        actual,
                        format!("symlink points to {} instead of CAS blob", link_target.display()),
                        PlanAction::Relink,
                    );
                }
                if !self.store.verify(&expected_blob, &t.canonical_hash) {
                    return (
                        false,
                        "STORE_TAMPERED".into(),
                        "CAS blob hash or 0444 permission drifted".into(),
                        PlanAction::Update,
                    );
                }
                (true, t.canonical_hash.clone(), "intact (Class A RO symlink)".into(), PlanAction::NoOp)
            }
            ResourceClass::ClassB => {
                if !t.target_path.exists() {
                    return (
                        false,
                        "MISSING".into(),
                        "shared config file does not exist".into(),
                        PlanAction::Create,
                    );
                }
                let Ok(raw) = fs::read_to_string(&t.target_path) else {
                    return (false, "UNREADABLE".into(), "cannot read file".into(), PlanAction::Update);
                };
                let actual_res = match &t.format {
                    PatchFormat::JsonTopKey(k) => canonical_json_key_hash(&raw, k),
                    PatchFormat::TomlTable(k) => canonical_toml_table_hash(&raw, k),
                    PatchFormat::RawBytes => Ok(CasStore::sha256_bytes(raw.as_bytes())),
                };
                match actual_res {
                    Ok(actual) if actual == t.canonical_hash => (
                        true,
                        actual,
                        "intact (Class B owned subtree matches)".into(),
                        PlanAction::NoOp,
                    ),
                    Ok(actual) => (
                        false,
                        actual,
                        "owned subtree drifted from manifest".into(),
                        PlanAction::Update,
                    ),
                    Err(e) => (
                        false,
                        "PARSE_ERR".into(),
                        format!("parse error: {}", e),
                        PlanAction::Update,
                    ),
                }
            }
        }
    }

    fn compute_diff_preview(&self, t: &ProjectedTarget) -> Option<String> {
        if t.class != ResourceClass::ClassB {
            return None;
        }
        let desired_keys: std::collections::BTreeSet<String> =
            serde_json::from_str::<Value>(&t.desired_payload)
                .ok()
                .and_then(|v| v.as_object().map(|m| m.keys().cloned().collect()))
                .unwrap_or_default();
        let existing_keys: std::collections::BTreeSet<String> =
            fs::read_to_string(&t.target_path)
                .ok()
                .and_then(|raw| match &t.format {
                    PatchFormat::JsonTopKey(k) => serde_json::from_str::<Value>(&raw)
                        .ok()
                        .and_then(|v| v.get(k)?.as_object().map(|m| m.keys().cloned().collect())),
                    PatchFormat::TomlTable(k) => toml::from_str::<toml::Value>(&raw)
                        .ok()
                        .and_then(|v| v.get(k)?.as_table().map(|m| m.keys().cloned().collect())),
                    PatchFormat::RawBytes => None,
                })
                .unwrap_or_default();
        let added: Vec<_> = desired_keys.difference(&existing_keys).cloned().collect();
        let removed: Vec<_> = existing_keys.difference(&desired_keys).cloned().collect();
        let mut parts = Vec::new();
        if !added.is_empty() {
            parts.push(format!("+[{}]", added.join(", ")));
        }
        if !removed.is_empty() {
            parts.push(format!("-[{}]", removed.join(", ")));
        }
        if parts.is_empty() {
            parts.push("~[modified values]".into());
        }
        Some(parts.join(" "))
    }

    pub fn plan(&self, manifest: &EnvManifest) -> Result<PlanReport> {
        let targets = compile_targets(&self.home, manifest)?;
        let mut items = Vec::new();
        let mut changes_needed = 0usize;
        for t in targets {
            let (_intact, _actual, reason, action) = self.inspect_target(&t);
            let diff_preview = if action != PlanAction::NoOp {
                changes_needed += 1;
                self.compute_diff_preview(&t)
            } else {
                None
            };
            items.push(PlanItem {
                harness: t.harness,
                target_path: t.target_path,
                class: t.class,
                action,
                reason,
                diff_preview,
            });
        }
        Ok(PlanReport {
            profile: manifest.active_profile.clone(),
            items,
            changes_needed,
        })
    }

    fn snapshot_file(&self, path: &Path) -> Result<SnapshotFileRow> {
        let target_path = path.to_string_lossy().to_string();
        if !path.exists() && !path.is_symlink() {
            return Ok(SnapshotFileRow {
                target_path,
                existed: false,
                was_symlink: false,
                symlink_target: None,
                mode: 0o644,
                content: None,
                sha256: None,
            });
        }
        let meta = fs::symlink_metadata(path)?;
        let mode = meta.permissions().mode() & 0o777;
        if meta.file_type().is_symlink() {
            let link = fs::read_link(path)?.to_string_lossy().to_string();
            return Ok(SnapshotFileRow {
                target_path,
                existed: true,
                was_symlink: true,
                symlink_target: Some(link),
                mode,
                content: None,
                sha256: None,
            });
        }
        let bytes = fs::read(path)?;
        let sha = CasStore::sha256_bytes(&bytes);
        Ok(SnapshotFileRow {
            target_path,
            existed: true,
            was_symlink: false,
            symlink_target: None,
            mode,
            content: Some(bytes),
            sha256: Some(sha),
        })
    }

    /// Project a single target (used by both `apply` and real-time drift `heal`).
    /// Returns Ok(true) if filesystem was modified, Ok(false) if already intact (0-write idempotent).
    pub fn project_one(&self, t: &ProjectedTarget) -> Result<(bool, Option<PathBuf>)> {
        let (intact, _, _, _) = self.inspect_target(t);
        if intact {
            let store_p = if t.class == ResourceClass::ClassA {
                Some(self.store.blob_path(&t.canonical_hash, &t.ext))
            } else {
                None
            };
            return Ok((false, store_p));
        }

        if let Some(parent) = t.target_path.parent() {
            fs::create_dir_all(parent)?;
        }

        match t.class {
            ResourceClass::ClassA => {
                let blob = self.store.put(t.desired_payload.as_bytes(), &t.ext)?;
                let parent = t.target_path.parent().unwrap_or_else(|| Path::new("."));
                let tmp_link = parent.join(format!(".plinth-link-{}.tmp", Uuid::new_v4()));
                if tmp_link.exists() || tmp_link.is_symlink() {
                    let _ = fs::remove_file(&tmp_link);
                }
                symlink(&blob.path, &tmp_link)?;
                fs::rename(&tmp_link, &t.target_path).with_context(|| {
                    format!("failed atomic symlink replace at {}", t.target_path.display())
                })?;
                Ok((true, Some(blob.path)))
            }
            ResourceClass::ClassB => {
                let existing = if t.target_path.exists() {
                    fs::read_to_string(&t.target_path)?
                } else {
                    String::new()
                };
                // I1-14: Refuse destructive overwrite if existing Class B file is syntactically corrupted
                if !existing.trim().is_empty() {
                    match &t.format {
                        PatchFormat::JsonTopKey(_) => {
                            serde_json::from_str::<Value>(&existing).with_context(|| {
                                format!(
                                    "refusing destructive overwrite of corrupted JSON file {}",
                                    t.target_path.display()
                                )
                            })?;
                        }
                        PatchFormat::TomlTable(_) => {
                            toml::from_str::<toml::Value>(&existing).with_context(|| {
                                format!(
                                    "refusing destructive overwrite of corrupted TOML file {}",
                                    t.target_path.display()
                                )
                            })?;
                        }
                        PatchFormat::RawBytes => {}
                    }
                }
                let desired_val: Value = serde_json::from_str(&t.desired_payload)?;
                let (patched, changed) = match &t.format {
                    PatchFormat::JsonTopKey(k) => patch_json_top_key(&existing, k, &desired_val)?,
                    PatchFormat::TomlTable(k) => patch_toml_table(&existing, k, &desired_val)?,
                    PatchFormat::RawBytes => (t.desired_payload.clone(), existing != t.desired_payload),
                };
                if !changed && t.target_path.exists() {
                    return Ok((false, None));
                }
                let parent = t.target_path.parent().unwrap_or_else(|| Path::new("."));
                let tmp = parent.join(format!(".plinth-patch-{}.tmp", Uuid::new_v4()));
                fs::write(&tmp, patched.as_bytes())?;
                // I1-19: Enforce restrictive 0600 if payload carries headers/env, else preserve existing mode
                let has_sensitive = t.desired_payload.contains("\"headers\"")
                    || t.desired_payload.contains("\"http_headers\"")
                    || t.desired_payload.contains("\"env\"");
                if has_sensitive {
                    let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
                } else if let Ok(meta) = fs::metadata(&t.target_path) {
                    let mode = meta.permissions().mode() & 0o777;
                    if mode != 0 {
                        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(mode));
                    }
                }
                fs::rename(&tmp, &t.target_path)?;
                Ok((true, None))
            }
        }
    }

    /// Transactional, 100% idempotent apply: if no changes are needed, writes 0 files and creates 0 snapshots.
    pub fn apply(&self, manifest: &EnvManifest, reason: &str) -> Result<ApplyReport> {
        self.apply_with_prev_manifest(manifest, reason, None)
    }

    /// Transactional, 100% idempotent apply recording the pre-mutation `env.toml` text into the snapshot.
    pub fn apply_with_prev_manifest(
        &self,
        manifest: &EnvManifest,
        reason: &str,
        prev_manifest_toml: Option<&str>,
    ) -> Result<ApplyReport> {
        // I1-12: Pre-flight manifest validation before mutating disk
        let val = manifest.validate();
        if !val.valid {
            let errs: Vec<String> = val
                .issues
                .iter()
                .filter(|i| i.is_error)
                .map(|i| format!("{}: {}", i.path, i.message))
                .collect();
            return Err(anyhow!("manifest validation failed:\n  {}", errs.join("\n  ")));
        }

        let targets = compile_targets(&self.home, manifest)?;
        let mut plan_items = Vec::new();
        let mut dirty_indices = Vec::new();

        for (i, t) in targets.iter().enumerate() {
            let (_intact, _actual, r, action) = self.inspect_target(t);
            let diff_preview = if action != PlanAction::NoOp {
                dirty_indices.push(i);
                self.compute_diff_preview(t)
            } else {
                None
            };
            plan_items.push(PlanItem {
                harness: t.harness.clone(),
                target_path: t.target_path.clone(),
                class: t.class,
                action,
                reason: r,
                diff_preview,
            });
        }

        let vault_changes = crate::sync_skill_vault_symlinks(&self.home, manifest).unwrap_or(0);
        if dirty_indices.is_empty() && vault_changes == 0 {
            return Ok(ApplyReport {
                snapshot_id: None,
                applied_count: 0,
                noop_count: targets.len(),
                items: plan_items,
            });
        }

        let snap_id = format!(
            "snap-{}-{}",
            Utc::now().format("%Y%m%dT%H%M%S%6f"),
            &Uuid::new_v4().simple().to_string()[..4]
        );
        let prev_toml = prev_manifest_toml
            .map(str::to_string)
            .or_else(|| fs::read_to_string(self.data_dir.join("env.toml")).ok());
        self.db.create_snapshot_with_manifest(
            &snap_id,
            reason,
            &manifest.sha256(),
            prev_toml.as_deref(),
        )?;

        for &idx in &dirty_indices {
            let t = &targets[idx];
            let snap_row = self.snapshot_file(&t.target_path)?;
            self.db.record_snapshot_file(&snap_id, &snap_row)?;
        }

        let mut applied_count = 0usize;
        for &idx in &dirty_indices {
            let t = &targets[idx];
            let t0 = std::time::Instant::now();
            let (changed, store_p) = self.project_one(t)?;
            if changed {
                applied_count += 1;
                let owned_key = match &t.format {
                    PatchFormat::JsonTopKey(k) | PatchFormat::TomlTable(k) => Some(k.clone()),
                    PatchFormat::RawBytes => None,
                };
                self.db.upsert_managed_resource(&ManagedResourceRow {
                    target_path: t.target_path.to_string_lossy().to_string(),
                    harness: t.harness.clone(),
                    class: format!("{:?}", t.class),
                    owned_key,
                    expected_hash: t.canonical_hash.clone(),
                    store_path: store_p.map(|p| p.to_string_lossy().to_string()),
                    updated_at: Utc::now().to_rfc3339(),
                })?;
                self.db.log_audit(
                    "apply",
                    &t.harness,
                    &t.target_path.to_string_lossy(),
                    &t.description,
                    t0.elapsed().as_secs_f64() * 1000.0,
                    false,
                )?;
            }
        }

        Ok(ApplyReport {
            snapshot_id: Some(snap_id),
            applied_count,
            noop_count: targets.len() - applied_count,
            items: plan_items,
        })
    }

    pub fn rollback(&self, snapshot_id: Option<&str>) -> Result<RollbackReport> {
        self.rollback_filtered(snapshot_id, None, None, false)
    }

    /// Selective + dry-run + pre-rollback safety snapshot rollback (I7-03..I7-06).
    pub fn rollback_filtered(
        &self,
        snapshot_id: Option<&str>,
        harness_filter: Option<&str>,
        path_filter: Option<&Path>,
        dry_run: bool,
    ) -> Result<RollbackReport> {
        let id = match snapshot_id {
            Some(s) => s.to_string(),
            None => self
                .db
                .latest_snapshot_id()?
                .ok_or_else(|| anyhow!("no snapshots found to rollback"))?,
        };
        let mut files = self.db.get_snapshot_files(&id)?;
        if let Some(h) = harness_filter {
            let managed = self.db.list_managed_resources()?;
            let allowed_paths: HashSet<String> = managed
                .into_iter()
                .filter(|r| r.harness == h)
                .map(|r| r.target_path)
                .collect();
            files.retain(|f| allowed_paths.contains(&f.target_path));
        }
        if let Some(pf) = path_filter {
            let ps = pf.to_string_lossy().to_string();
            files.retain(|f| f.target_path == ps);
        }

        let prev_manifest_toml = if harness_filter.is_none() && path_filter.is_none() {
            self.db.get_snapshot_manifest(&id)?
        } else {
            None
        };

        if dry_run {
            return Ok(RollbackReport {
                snapshot_id: id,
                restored_files: files.len(),
            });
        }

        // I7-03: Pre-rollback safety snapshot so rollback itself can be undone
        if !files.is_empty() || prev_manifest_toml.is_some() {
            let safety_id = format!("pre-rb-{}", Utc::now().format("%Y%m%dT%H%M%S%3f"));
            let cur_toml = fs::read_to_string(self.data_dir.join("env.toml")).ok();
            let _ = self.db.create_snapshot_with_manifest(
                &safety_id,
                &format!("pre_rollback:{}", id),
                "rollback",
                cur_toml.as_deref(),
            );
            for f in &files {
                if let Ok(row) = self.snapshot_file(Path::new(&f.target_path)) {
                    let _ = self.db.record_snapshot_file(&safety_id, &row);
                }
            }
        }

        if let Some(prev_toml) = prev_manifest_toml {
            let env_path = self.data_dir.join("env.toml");
            fs::create_dir_all(&self.data_dir)?;
            let tmp = self.data_dir.join(format!(".env-rb-{}.tmp", Uuid::new_v4()));
            fs::write(&tmp, prev_toml.as_bytes())?;
            fs::rename(&tmp, &env_path)?;
            if let Ok(restored_manifest) = EnvManifest::parse_str(&prev_toml) {
                let _ = crate::sync_skill_vault_symlinks(&self.home, &restored_manifest);
            }
        }

        let mut restored = 0usize;
        for f in files {
            let p = PathBuf::from(&f.target_path);
            if !f.existed {
                if p.exists() || p.is_symlink() {
                    let _ = fs::remove_file(&p);
                }
                restored += 1;
                continue;
            }
            if let Some(parent) = p.parent() {
                fs::create_dir_all(parent)?;
            }
            if f.was_symlink {
                if let Some(link_target) = f.symlink_target {
                    let tmp = p
                        .parent()
                        .unwrap_or_else(|| Path::new("."))
                        .join(format!(".plinth-rb-{}.tmp", Uuid::new_v4()));
                    symlink(&link_target, &tmp)?;
                    fs::rename(&tmp, &p)?;
                }
            } else if let Some(bytes) = f.content {
                let tmp = p
                    .parent()
                    .unwrap_or_else(|| Path::new("."))
                    .join(format!(".plinth-rb-{}.tmp", Uuid::new_v4()));
                fs::write(&tmp, &bytes)?;
                let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(f.mode));
                fs::rename(&tmp, &p)?;
            }
            restored += 1;
        }
        self.db.log_audit(
            "rollback",
            harness_filter.unwrap_or("all"),
            &id,
            &format!("restored {} file(s)", restored),
            0.0,
            false,
        )?;
        Ok(RollbackReport {
            snapshot_id: id,
            restored_files: restored,
        })
    }

    /// Manual verified snapshot creation rejecting corrupted JSON/TOML files (I7-01, I7-02).
    pub fn create_manual_snapshot(&self, manifest: &EnvManifest, reason: &str, verify_syntax: bool) -> Result<String> {
        let targets = compile_targets(&self.home, manifest)?;
        if verify_syntax {
            for t in &targets {
                if t.target_path.exists() {
                    let raw = fs::read_to_string(&t.target_path)?;
                    if t.ext == "json" && serde_json::from_str::<Value>(&raw).is_err() {
                        return Err(anyhow!(
                            "refusing verified snapshot: {} contains malformed JSON",
                            t.target_path.display()
                        ));
                    }
                    if t.ext == "toml" && toml::from_str::<toml::Value>(&raw).is_err() {
                        return Err(anyhow!(
                            "refusing verified snapshot: {} contains malformed TOML",
                            t.target_path.display()
                        ));
                    }
                }
            }
        }
        let snap_id = format!("manual-{}", Utc::now().format("%Y%m%dT%H%M%S%3f"));
        let cur_toml = fs::read_to_string(self.data_dir.join("env.toml"))
            .ok()
            .or_else(|| toml::to_string_pretty(manifest).ok());
        self.db.create_snapshot_with_manifest(
            &snap_id,
            reason,
            &manifest.sha256(),
            cur_toml.as_deref(),
        )?;
        for t in &targets {
            let row = self.snapshot_file(&t.target_path)?;
            self.db.record_snapshot_file(&snap_id, &row)?;
        }
        Ok(snap_id)
    }

    /// Compare a snapshot against the current live filesystem (I7-07).
    pub fn snapshot_diff(&self, snapshot_id: &str) -> Result<Vec<SnapshotDiffEntry>> {
        let files = self.db.get_snapshot_files(snapshot_id)?;
        let mut out = Vec::new();
        for f in files {
            let p = Path::new(&f.target_path);
            let cur_sha = if p.exists() {
                fs::read(p).ok().map(|b| CasStore::sha256_bytes(&b))
            } else {
                None
            };
            let status = match (f.existed, &f.sha256, &cur_sha) {
                (false, _, None) => "unchanged",
                (false, _, Some(_)) => "created_since",
                (true, _, None) => "missing",
                (true, Some(s), Some(c)) if s == c => "unchanged",
                _ => "modified",
            };
            out.push(SnapshotDiffEntry {
                target_path: f.target_path,
                status: status.into(),
                snapshot_sha: f.sha256,
                current_sha: cur_sha,
            });
        }
        Ok(out)
    }

    /// Prune old snapshots + safe CAS store garbage collection (I7-09..I7-12).
    pub fn gc(&self, keep_snapshots: usize, dry_run: bool) -> Result<GcReport> {
        let pruned_snapshots = if dry_run {
            let total = self.db.list_snapshots(10_000)?.len();
            total.saturating_sub(keep_snapshots.max(1))
        } else {
            self.db.prune_snapshots(keep_snapshots)?
        };

        let mut referenced = HashSet::new();
        for r in self.db.list_managed_resources()? {
            if let Some(sp) = r.store_path {
                referenced.insert(PathBuf::from(sp));
            }
        }
        for sp in self.db.list_all_snapshot_symlink_targets()? {
            referenced.insert(PathBuf::from(sp));
        }

        let (removed_blobs, reclaimed_bytes) = self.store.gc(&referenced, dry_run)?;
        Ok(GcReport {
            dry_run,
            pruned_snapshots,
            removed_blobs,
            reclaimed_bytes,
        })
    }

    /// Scan `~/.claude/backups/` for newest syntactically valid `~/.claude.json` salvage candidates (I7-13).
    pub fn salvage_candidates(&self) -> Vec<SalvageCandidate> {
        let mut cands = Vec::new();
        let backup_dir = self.home.join(".claude/backups");
        if let Ok(rd) = fs::read_dir(&backup_dir) {
            let mut entries: Vec<_> = rd.flatten().collect();
            entries.sort_by_key(|e| std::cmp::Reverse(e.metadata().and_then(|m| m.modified()).ok()));
            for e in entries {
                let p = e.path();
                if p.is_file() && e.file_name().to_string_lossy().contains(".claude.json") {
                    if let Ok(raw) = fs::read_to_string(&p) {
                        let valid = raw.len() > 2 && serde_json::from_str::<Value>(&raw).is_ok();
                        cands.push(SalvageCandidate {
                            source: "claude_backups".into(),
                            path: p,
                            valid_syntax: valid,
                            bytes: raw.len(),
                        });
                    }
                }
            }
        }
        cands
    }

    /// Atomically salvage a corrupted `~/.claude.json` from the newest valid backup (I7-14).
    pub fn salvage_claude_json(&self) -> Result<PathBuf> {
        let best = self
            .salvage_candidates()
            .into_iter()
            .find(|c| c.valid_syntax)
            .ok_or_else(|| anyhow!("no syntactically valid ~/.claude.json backup found"))?;
        let bytes = fs::read(&best.path)?;
        let dst = self.home.join(".claude.json");
        let tmp = self.home.join(format!(".claude.json.salvage-{}.tmp", Uuid::new_v4()));
        fs::write(&tmp, &bytes)?;
        fs::rename(&tmp, &dst)?;
        self.db.log_audit(
            "salvage",
            "claude",
            &dst.to_string_lossy(),
            &format!("salvaged from {}", best.path.display()),
            0.0,
            true,
        )?;
        Ok(best.path)
    }

    pub fn status(&self, manifest: &EnvManifest) -> Result<StatusReport> {
        let targets = compile_targets(&self.home, manifest)?;
        let mut by_harness: BTreeMap<String, Vec<TargetLiveState>> = BTreeMap::new();
        let mut total_drifted = 0usize;
        let total_managed = targets.len();

        for t in targets {
            let (intact, actual_hash, detail, _) = self.inspect_target(&t);
            if !intact {
                total_drifted += 1;
            }
            by_harness.entry(t.harness).or_default().push(TargetLiveState {
                target_path: t.target_path,
                class: t.class,
                intact,
                detail,
                expected_hash: t.canonical_hash,
                actual_hash,
            });
        }

        let harnesses = by_harness
            .into_iter()
            .map(|(harness, list)| {
                let managed_count = list.len();
                let intact_count = list.iter().filter(|x| x.intact).count();
                HarnessStatus {
                    harness,
                    managed_count,
                    intact_count,
                    drifted_count: managed_count - intact_count,
                    targets: list,
                }
            })
            .collect();

        Ok(StatusReport {
            active_profile: manifest.active_profile.clone(),
            harnesses,
            total_managed,
            total_drifted,
        })
    }

    pub fn diff(&self, manifest: &EnvManifest) -> Result<Vec<DriftItem>> {
        let targets = compile_targets(&self.home, manifest)?;
        let mut drifts = Vec::new();
        for t in targets {
            let (intact, actual_hash, detail, _) = self.inspect_target(&t);
            if !intact {
                drifts.push(DriftItem {
                    harness: t.harness,
                    target_path: t.target_path,
                    class: t.class,
                    expected_hash: t.canonical_hash,
                    actual_hash,
                    detail,
                });
            }
        }
        Ok(drifts)
    }
}
