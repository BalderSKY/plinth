use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// Content-Addressed Read-Only Store (~/.substrate/store/)
/// Directory is locked to 0o555 and blobs to 0o444 so symlink-resolving CLIs
/// (claude, codex, magpie) immediately fail with EACCES if they attempt temp-file rename inside the store.
#[derive(Debug, Clone)]
pub struct CasStore {
    root: PathBuf,
}

#[derive(Debug, Clone)]
pub struct StoreBlob {
    pub sha256: String,
    pub path: PathBuf,
}

impl CasStore {
    pub fn new(root: PathBuf) -> Result<Self> {
        if !root.exists() {
            fs::create_dir_all(&root)?;
        }
        let store = Self { root };
        store.lock_dir()?;
        Ok(store)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn sha256_bytes(bytes: &[u8]) -> String {
        hex::encode(Sha256::digest(bytes))
    }

    pub fn blob_path(&self, sha256: &str, ext: &str) -> PathBuf {
        let safe_ext = ext.trim_start_matches('.');
        if safe_ext.is_empty() {
            self.root.join(sha256)
        } else {
            self.root.join(format!("{}.{}", sha256, safe_ext))
        }
    }

    /// Store immutable bytes and return the locked blob path (dir=0555, file=0444).
    pub fn put(&self, bytes: &[u8], ext: &str) -> Result<StoreBlob> {
        let sha = Self::sha256_bytes(bytes);
        let dest = self.blob_path(&sha, ext);

        if dest.exists() {
            if let Ok(existing) = fs::read(&dest) {
                if Self::sha256_bytes(&existing) == sha {
                    self.ensure_blob_locked(&dest)?;
                    self.lock_dir()?;
                    return Ok(StoreBlob { sha256: sha, path: dest });
                }
            }
        }

        // Temporarily unlock store dir, write atomically, re-lock blob and dir.
        self.unlock_dir()?;
        let res = (|| -> Result<()> {
            if dest.exists() {
                let _ = fs::set_permissions(&dest, fs::Permissions::from_mode(0o644));
            }
            let tmp = self.root.join(format!(".tmp-{}-{}", std::process::id(), &sha[..12]));
            fs::write(&tmp, bytes)
                .with_context(|| format!("failed writing CAS temp blob {}", tmp.display()))?;
            fs::set_permissions(&tmp, fs::Permissions::from_mode(0o444))?;
            fs::rename(&tmp, &dest)?;
            Ok(())
        })();
        let _ = self.lock_dir();
        res?;

        Ok(StoreBlob { sha256: sha, path: dest })
    }

    pub fn verify(&self, path: &Path, expected_sha: &str) -> bool {
        let Ok(bytes) = fs::read(path) else {
            return false;
        };
        if Self::sha256_bytes(&bytes) != expected_sha {
            return false;
        }
        if let Ok(meta) = fs::metadata(path) {
            if (meta.permissions().mode() & 0o222) != 0 {
                return false;
            }
        }
        true
    }

    pub fn ensure_blob_locked(&self, path: &Path) -> Result<()> {
        if let Ok(meta) = fs::metadata(path) {
            if (meta.permissions().mode() & 0o777) != 0o444 {
                fs::set_permissions(path, fs::Permissions::from_mode(0o444))?;
            }
        }
        Ok(())
    }

    pub fn unlock_dir(&self) -> Result<()> {
        if self.root.exists() {
            fs::set_permissions(&self.root, fs::Permissions::from_mode(0o755))?;
        }
        Ok(())
    }

    pub fn lock_dir(&self) -> Result<()> {
        if self.root.exists() {
            fs::set_permissions(&self.root, fs::Permissions::from_mode(0o555))?;
        }
        Ok(())
    }

    /// Garbage-collect unreferenced blobs from the CAS store while maintaining 0555/0444 locks (I7-11).
    /// Returns `(removed_count, reclaimed_bytes)`.
    pub fn gc(
        &self,
        referenced: &std::collections::HashSet<PathBuf>,
        dry_run: bool,
    ) -> Result<(usize, u64)> {
        if !self.root.exists() {
            return Ok((0, 0));
        }
        let mut candidates = Vec::new();
        for entry in fs::read_dir(&self.root)?.flatten() {
            let p = entry.path();
            if p.is_file() && !referenced.contains(&p) {
                let sz = entry.metadata().map(|m| m.len()).unwrap_or(0);
                candidates.push((p, sz));
            }
        }
        if candidates.is_empty() || dry_run {
            let bytes: u64 = candidates.iter().map(|(_, s)| *s).sum();
            return Ok((candidates.len(), bytes));
        }

        self.unlock_dir()?;
        let mut removed = 0usize;
        let mut bytes = 0u64;
        for (p, sz) in candidates {
            let _ = fs::set_permissions(&p, fs::Permissions::from_mode(0o644));
            if fs::remove_file(&p).is_ok() {
                removed += 1;
                bytes += sz;
            }
        }
        let _ = self.lock_dir();
        Ok((removed, bytes))
    }
}
