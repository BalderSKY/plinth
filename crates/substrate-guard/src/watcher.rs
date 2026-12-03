use anyhow::{Context, Result};
use chrono::Utc;
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use substrate_adapters::{compile_targets, ProjectionEngine};
use substrate_core::{DriftMode, EnvManifest, ProjectedTarget};
use tokio::sync::broadcast;
use tracing::{info, warn};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuardEvent {
    pub ts: String,
    pub event_type: String,
    pub harness: String,
    pub target_path: String,
    pub detail: String,
    pub latency_ms: f64,
    pub healed: bool,
}

pub struct GuardHandle {
    running: Arc<AtomicBool>,
    pub events_tx: broadcast::Sender<GuardEvent>,
    targets: Arc<Mutex<Vec<ProjectedTarget>>>,
    mode: Arc<Mutex<DriftMode>>,
}

impl GuardHandle {
    pub fn stop(&self) {
        self.running.store(false, Ordering::SeqCst);
    }

    pub fn reload(&self, home: &std::path::Path, manifest: &EnvManifest) -> Result<()> {
        let compiled = compile_targets(home, manifest)?;
        *self.targets.lock().unwrap() = compiled;
        *self.mode.lock().unwrap() = manifest.drift.mode.clone();
        Ok(())
    }

    pub fn subscribe(&self) -> broadcast::Receiver<GuardEvent> {
        self.events_tx.subscribe()
    }
}

/// Start the real-time `inotify` drift guard watching all managed target parent dirs + CAS store dir.
/// Features:
/// - Sub-2ms Class A (symlink_ro + store integrity) and Class B (field-level subtree) auto-heal
/// - Self-write debounce window (prevents reacting to our own atomic rename)
/// - Per-target oscillation circuit breaker (halts infinite heal loop if another control plane fights us)
pub fn start_drift_guard(
    engine: Arc<ProjectionEngine>,
    manifest: EnvManifest,
) -> Result<GuardHandle> {
    let compiled = compile_targets(&engine.home, &manifest)?;
    let (events_tx, _) = broadcast::channel::<GuardEvent>(256);
    let running = Arc::new(AtomicBool::new(true));
    let targets = Arc::new(Mutex::new(compiled.clone()));
    let mode = Arc::new(Mutex::new(manifest.drift.mode.clone()));

    let max_heals = manifest.drift.circuit_breaker_max_heals.max(1);
    let cb_window = Duration::from_secs(manifest.drift.circuit_breaker_window_secs.max(1));

    let running_bg = running.clone();
    let targets_bg = targets.clone();
    let mode_bg = mode.clone();
    let tx_bg = events_tx.clone();
    let engine_bg = engine.clone();

    // Collect watch directories: parent dir of every managed target + CAS store dir
    let mut watch_dirs: HashSet<PathBuf> = HashSet::new();
    watch_dirs.insert(engine.store.root().to_path_buf());
    for t in &compiled {
        if let Some(parent) = t.target_path.parent() {
            let _ = std::fs::create_dir_all(parent);
            watch_dirs.insert(parent.to_path_buf());
        }
    }

    let (notify_tx, notify_rx) = std::sync::mpsc::channel::<notify::Result<Event>>();
    let mut watcher: RecommendedWatcher =
        notify::recommended_watcher(move |res| {
            let _ = notify_tx.send(res);
        })
        .context("failed to initialize notify watcher")?;

    for d in &watch_dirs {
        if d.exists() {
            let _ = watcher.watch(d, RecursiveMode::NonRecursive);
        }
    }

    std::thread::Builder::new()
        .name("substrate-guard".into())
        .spawn(move || {
            let _keep_watcher_alive = watcher;
            let mut last_self_write: HashMap<PathBuf, Instant> = HashMap::new();
            let mut heal_history: HashMap<PathBuf, VecDeque<Instant>> = HashMap::new();
            let mut tripped_breakers: HashSet<PathBuf> = HashSet::new();
            let debounce = Duration::from_millis(25);

            while running_bg.load(Ordering::SeqCst) {
                match notify_rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(Ok(_ev)) => {
                        // Drain any queued burst events so we inspect once cleanly
                        while notify_rx.try_recv().is_ok() {}
                        let snapshot_targets = targets_bg.lock().unwrap().clone();
                        let cur_mode = mode_bg.lock().unwrap().clone();

                        for t in &snapshot_targets {
                            if let Some(ts) = last_self_write.get(&t.target_path) {
                                if ts.elapsed() < debounce {
                                    continue;
                                }
                            }
                            if tripped_breakers.contains(&t.target_path) {
                                continue;
                            }

                            let t0 = Instant::now();
                            let (intact, _actual, detail, _) = engine_bg.inspect_target(t);
                            if intact {
                                continue;
                            }

                            if cur_mode == DriftMode::AlertOnly {
                                let ev = GuardEvent {
                                    ts: Utc::now().to_rfc3339(),
                                    event_type: "drift_detected".into(),
                                    harness: t.harness.clone(),
                                    target_path: t.target_path.to_string_lossy().to_string(),
                                    detail,
                                    latency_ms: t0.elapsed().as_secs_f64() * 1000.0,
                                    healed: false,
                                };
                                let _ = engine_bg.db.log_audit(
                                    &ev.event_type,
                                    &ev.harness,
                                    &ev.target_path,
                                    &ev.detail,
                                    ev.latency_ms,
                                    false,
                                );
                                let _ = tx_bg.send(ev);
                                continue;
                            }

                            // Circuit breaker check
                            let hist = heal_history.entry(t.target_path.clone()).or_default();
                            let now = Instant::now();
                            while let Some(&front) = hist.front() {
                                if now.duration_since(front) > cb_window {
                                    hist.pop_front();
                                } else {
                                    break;
                                }
                            }
                            if hist.len() >= max_heals {
                                tripped_breakers.insert(t.target_path.clone());
                                let msg = format!(
                                    "Oscillation circuit breaker tripped ({} heals in {}s) — possible external control-plane conflict",
                                    max_heals,
                                    cb_window.as_secs()
                                );
                                warn!("{}: {}", t.target_path.display(), msg);
                                let ev = GuardEvent {
                                    ts: Utc::now().to_rfc3339(),
                                    event_type: "circuit_breaker".into(),
                                    harness: t.harness.clone(),
                                    target_path: t.target_path.to_string_lossy().to_string(),
                                    detail: msg,
                                    latency_ms: t0.elapsed().as_secs_f64() * 1000.0,
                                    healed: false,
                                };
                                let _ = engine_bg.db.log_audit(
                                    &ev.event_type,
                                    &ev.harness,
                                    &ev.target_path,
                                    &ev.detail,
                                    ev.latency_ms,
                                    false,
                                );
                                let _ = tx_bg.send(ev);
                                continue;
                            }

                            // Auto-heal!
                            last_self_write.insert(t.target_path.clone(), Instant::now());
                            match engine_bg.project_one(t) {
                                Ok((true, _)) => {
                                    hist.push_back(Instant::now());
                                    let lat_ms = t0.elapsed().as_secs_f64() * 1000.0;
                                    info!(
                                        "healed {} ({}) in {:.2}ms: {}",
                                        t.target_path.display(),
                                        t.harness,
                                        lat_ms,
                                        detail
                                    );
                                    let ev = GuardEvent {
                                        ts: Utc::now().to_rfc3339(),
                                        event_type: "drift_healed".into(),
                                        harness: t.harness.clone(),
                                        target_path: t.target_path.to_string_lossy().to_string(),
                                        detail,
                                        latency_ms: lat_ms,
                                        healed: true,
                                    };
                                    let _ = engine_bg.db.log_audit(
                                        &ev.event_type,
                                        &ev.harness,
                                        &ev.target_path,
                                        &ev.detail,
                                        lat_ms,
                                        true,
                                    );
                                    let _ = tx_bg.send(ev);
                                }
                                Ok((false, _)) => {}
                                Err(e) => {
                                    warn!("failed to heal {}: {}", t.target_path.display(), e);
                                }
                            }
                        }
                    }
                    Ok(Err(e)) => warn!("notify error: {}", e),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        })?;

    Ok(GuardHandle {
        running,
        events_tx,
        targets,
        mode,
    })
}
