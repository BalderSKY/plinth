use anyhow::{Context, Result};
use chrono::Utc;
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use plinth_adapters::{compile_targets, ProjectionEngine};
use plinth_core::{CasStore, DriftConfig, DriftMode, EnvManifest, ProjectedTarget};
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuardStatus {
    pub paused: bool,
    pub pause_remaining_secs: Option<u64>,
    pub total_heals: usize,
    pub total_alerts: usize,
    pub watched_targets: usize,
    pub tripped_breakers: Vec<String>,
}

struct PauseState {
    paused: bool,
    until: Option<Instant>,
}

pub struct GuardHandle {
    running: Arc<AtomicBool>,
    pub events_tx: broadcast::Sender<GuardEvent>,
    targets: Arc<Mutex<Vec<ProjectedTarget>>>,
    drift_cfg: Arc<Mutex<DriftConfig>>,
    pause_state: Arc<Mutex<PauseState>>,
    tripped_breakers: Arc<Mutex<HashSet<PathBuf>>>,
    total_heals: Arc<AtomicUsize>,
    total_alerts: Arc<AtomicUsize>,
    engine: Arc<ProjectionEngine>,
}

impl GuardHandle {
    pub fn stop(&self) {
        self.running.store(false, Ordering::SeqCst);
    }

    pub fn reload(&self, home: &std::path::Path, manifest: &EnvManifest) -> Result<()> {
        let compiled = compile_targets(home, manifest)?;
        *self.targets.lock().unwrap() = compiled;
        *self.drift_cfg.lock().unwrap() = manifest.drift.clone();
        Ok(())
    }

    /// Pause remediation (maintenance window), optionally auto-resuming after `duration` (I8-07, I8-08).
    pub fn pause(&self, duration: Option<Duration>) {
        let mut ps = self.pause_state.lock().unwrap();
        ps.paused = true;
        ps.until = duration.map(|d| Instant::now() + d);
        let detail = match duration {
            Some(d) => format!("Guard paused for {}s maintenance window", d.as_secs()),
            None => "Guard paused indefinitely (maintenance window)".into(),
        };
        let ev = GuardEvent {
            ts: Utc::now().to_rfc3339(),
            event_type: "guard_paused".into(),
            harness: "guard".into(),
            target_path: "*".into(),
            detail: detail.clone(),
            latency_ms: 0.0,
            healed: false,
        };
        let _ = self.engine.db.log_audit("guard_paused", "guard", "*", &detail, 0.0, false);
        let _ = self.events_tx.send(ev);
    }

    /// Immediately resume remediation (I8-09).
    pub fn resume(&self) {
        let mut ps = self.pause_state.lock().unwrap();
        ps.paused = false;
        ps.until = None;
        let ev = GuardEvent {
            ts: Utc::now().to_rfc3339(),
            event_type: "guard_resumed".into(),
            harness: "guard".into(),
            target_path: "*".into(),
            detail: "Guard resumed".into(),
            latency_ms: 0.0,
            healed: false,
        };
        let _ = self.engine.db.log_audit("guard_resumed", "guard", "*", "Guard resumed", 0.0, false);
        let _ = self.events_tx.send(ev);
    }

    pub fn is_paused(&self) -> bool {
        let mut ps = self.pause_state.lock().unwrap();
        if ps.paused {
            if let Some(until) = ps.until {
                if Instant::now() >= until {
                    ps.paused = false;
                    ps.until = None;
                    return false;
                }
            }
            return true;
        }
        false
    }

    /// Clear all tripped oscillation circuit breakers (I8-11).
    pub fn reset_breakers(&self) -> usize {
        let mut tb = self.tripped_breakers.lock().unwrap();
        let count = tb.len();
        tb.clear();
        let detail = format!("Cleared {} tripped circuit breaker(s)", count);
        let ev = GuardEvent {
            ts: Utc::now().to_rfc3339(),
            event_type: "breakers_reset".into(),
            harness: "guard".into(),
            target_path: "*".into(),
            detail: detail.clone(),
            latency_ms: 0.0,
            healed: false,
        };
        let _ = self.engine.db.log_audit("breakers_reset", "guard", "*", &detail, 0.0, false);
        let _ = self.events_tx.send(ev);
        count
    }

    pub fn status(&self) -> GuardStatus {
        let paused = self.is_paused();
        let pause_remaining_secs = {
            let ps = self.pause_state.lock().unwrap();
            ps.until.and_then(|u| {
                let now = Instant::now();
                (u > now).then(|| (u - now).as_secs())
            })
        };
        let tripped_breakers = self
            .tripped_breakers
            .lock()
            .unwrap()
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect();
        GuardStatus {
            paused,
            pause_remaining_secs,
            total_heals: self.total_heals.load(Ordering::SeqCst),
            total_alerts: self.total_alerts.load(Ordering::SeqCst),
            watched_targets: self.targets.lock().unwrap().len(),
            tripped_breakers,
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<GuardEvent> {
        self.events_tx.subscribe()
    }
}

pub fn start_drift_guard(
    engine: Arc<ProjectionEngine>,
    manifest: EnvManifest,
) -> Result<GuardHandle> {
    let compiled = compile_targets(&engine.home, &manifest)?;
    let (events_tx, _) = broadcast::channel::<GuardEvent>(256);
    let running = Arc::new(AtomicBool::new(true));
    let targets = Arc::new(Mutex::new(compiled.clone()));
    let drift_cfg = Arc::new(Mutex::new(manifest.drift.clone()));
    let pause_state = Arc::new(Mutex::new(PauseState {
        paused: false,
        until: None,
    }));
    let tripped_breakers = Arc::new(Mutex::new(HashSet::<PathBuf>::new()));
    let total_heals = Arc::new(AtomicUsize::new(0));
    let total_alerts = Arc::new(AtomicUsize::new(0));

    let running_bg = running.clone();
    let targets_bg = targets.clone();
    let drift_cfg_bg = drift_cfg.clone();
    let pause_bg = pause_state.clone();
    let tripped_bg = tripped_breakers.clone();
    let heals_bg = total_heals.clone();
    let alerts_bg = total_alerts.clone();
    let tx_bg = events_tx.clone();
    let engine_bg = engine.clone();

    let manifest_path = engine.store.root().parent().map(|d| d.join("env.toml"));
    let mut last_manifest_sha: Option<String> = manifest_path
        .as_ref()
        .and_then(|p| std::fs::read(p).ok())
        .map(|b| CasStore::sha256_bytes(&b));

    let mut watch_dirs: HashSet<PathBuf> = HashSet::new();
    watch_dirs.insert(engine.store.root().to_path_buf());
    if let Some(data_dir) = engine.store.root().parent() {
        watch_dirs.insert(data_dir.to_path_buf());
    }
    for t in &compiled {
        if let Some(parent) = t.target_path.parent() {
            let _ = std::fs::create_dir_all(parent);
            watch_dirs.insert(parent.to_path_buf());
        }
    }

    let (notify_tx, notify_rx) = std::sync::mpsc::channel::<notify::Result<Event>>();
    let mut watcher: RecommendedWatcher = notify::recommended_watcher(move |res| {
        let _ = notify_tx.send(res);
    })
    .context("failed to initialize notify watcher")?;

    for d in &watch_dirs {
        if d.exists() {
            let _ = watcher.watch(d, RecursiveMode::NonRecursive);
        }
    }

    std::thread::Builder::new()
        .name("plinth-guard".into())
        .spawn(move || {
            let mut watcher = watcher;
            let mut watched_dirs = watch_dirs;
            let mut last_self_write: HashMap<PathBuf, Instant> = HashMap::new();
            let mut heal_history: HashMap<PathBuf, VecDeque<Instant>> = HashMap::new();
            let mut last_reconcile = Instant::now();
            let mut pending_manifest_reconcile: Option<Instant> = None;

            while running_bg.load(Ordering::SeqCst) {
                let got_event = match notify_rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(Ok(_)) => {
                        while notify_rx.try_recv().is_ok() {}
                        true
                    }
                    Ok(Err(e)) => {
                        warn!("notify error: {}", e);
                        false
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => false,
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                };

                if let Some(mp) = &manifest_path {
                    if let Ok(bytes) = std::fs::read(mp) {
                        let sha = CasStore::sha256_bytes(&bytes);
                        if last_manifest_sha.as_deref() != Some(sha.as_str()) {
                            if let Ok(new_manifest) = EnvManifest::load(mp) {
                                if let Ok(new_targets) = compile_targets(&engine_bg.home, &new_manifest) {
                                    for t in &new_targets {
                                        if let Some(parent) = t.target_path.parent() {
                                            if watched_dirs.insert(parent.to_path_buf()) && parent.exists() {
                                                let _ = watcher.watch(parent, RecursiveMode::NonRecursive);
                                            }
                                        }
                                    }
                                    *targets_bg.lock().unwrap() = new_targets;
                                    *drift_cfg_bg.lock().unwrap() = new_manifest.drift.clone();
                                    last_manifest_sha = Some(sha);
                                    // Brief grace window so external `mcp-serve` / CLI `save() + apply()` finishes creating its snapshot before guard reconciles.
                                    pending_manifest_reconcile =
                                        Some(Instant::now() + Duration::from_millis(150));
                                }
                            }
                        }
                    }
                }

                let manifest_reconcile_due = if let Some(until) = pending_manifest_reconcile {
                    if Instant::now() >= until {
                        pending_manifest_reconcile = None;
                        true
                    } else {
                        continue;
                    }
                } else {
                    false
                };

                let cfg = drift_cfg_bg.lock().unwrap().clone();
                let periodic_due = cfg
                    .reconcile_interval_secs
                    .map(|secs| last_reconcile.elapsed() >= Duration::from_secs(secs.max(1)))
                    .unwrap_or(false);

                if !got_event && !periodic_due && !manifest_reconcile_due {
                    continue;
                }
                if periodic_due {
                    last_reconcile = Instant::now();
                }

                // Check maintenance pause window (with auto-expiry I8-08)
                {
                    let mut ps = pause_bg.lock().unwrap();
                    if ps.paused {
                        if let Some(until) = ps.until {
                            if Instant::now() >= until {
                                ps.paused = false;
                                ps.until = None;
                            } else {
                                continue;
                            }
                        } else {
                            continue;
                        }
                    }
                }

                let debounce = Duration::from_millis(cfg.debounce_ms);
                let max_heals = cfg.circuit_breaker_max_heals.max(1);
                let cb_window = Duration::from_secs(cfg.circuit_breaker_window_secs.max(1));
                let snapshot_targets = targets_bg.lock().unwrap().clone();

                for t in &snapshot_targets {
                    if let Some(ts) = last_self_write.get(&t.target_path) {
                        if ts.elapsed() < debounce {
                            continue;
                        }
                    }
                    if tripped_bg.lock().unwrap().contains(&t.target_path) {
                        continue;
                    }

                    let target_str = t.target_path.to_string_lossy().to_string();
                    // I8-04: Tiered policy resolution (allowlist -> per_path -> per_harness -> global)
                    let Some(eff_mode) = cfg.effective_mode(&t.harness, &target_str) else {
                        continue; // Allowlisted / exempt
                    };

                    let t0 = Instant::now();
                    let (intact, _actual, detail, _) = engine_bg.inspect_target(t);
                    if intact {
                        continue;
                    }

                    if eff_mode == DriftMode::AlertOnly {
                        alerts_bg.fetch_add(1, Ordering::SeqCst);
                        let ev = GuardEvent {
                            ts: Utc::now().to_rfc3339(),
                            event_type: "drift_detected".into(),
                            harness: t.harness.clone(),
                            target_path: target_str,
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
                        tripped_bg.lock().unwrap().insert(t.target_path.clone());
                        let msg = format!(
                            "Oscillation circuit breaker tripped ({} heals in {}s)",
                            max_heals,
                            cb_window.as_secs()
                        );
                        warn!("{}: {}", t.target_path.display(), msg);
                        let ev = GuardEvent {
                            ts: Utc::now().to_rfc3339(),
                            event_type: "circuit_breaker".into(),
                            harness: t.harness.clone(),
                            target_path: target_str,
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
                            heals_bg.fetch_add(1, Ordering::SeqCst);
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
                                target_path: target_str,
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
        })?;

    Ok(GuardHandle {
        running,
        events_tx,
        targets,
        drift_cfg,
        pause_state,
        tripped_breakers,
        total_heals,
        total_alerts,
        engine,
    })
}
