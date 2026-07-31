//! Owned supervision for unattended Company OS background loops.
//!
//! A loop runs inside a child task so a panic is observable by its supervisor.
//! The supervisor restarts it with bounded exponential backoff and exposes a
//! process-local health projection used by `/api/company/health`.

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::future::Future;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

#[derive(Clone, Debug, Serialize)]
struct WorkerHealth {
    state: String,
    restart_count: u64,
    registered_at: DateTime<Utc>,
    last_started_at: DateTime<Utc>,
    last_heartbeat_at: Option<DateTime<Utc>>,
    last_exit_at: Option<DateTime<Utc>>,
    last_exit: Option<String>,
    last_error: Option<String>,
    external_instance_id: Option<String>,
}

fn registry() -> &'static Mutex<BTreeMap<String, WorkerHealth>> {
    static REGISTRY: OnceLock<Mutex<BTreeMap<String, WorkerHealth>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn with_worker(name: &str, update: impl FnOnce(&mut WorkerHealth)) {
    let now = Utc::now();
    let mut workers = registry()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let worker = workers
        .entry(name.to_string())
        .or_insert_with(|| WorkerHealth {
            state: "starting".into(),
            restart_count: 0,
            registered_at: now,
            last_started_at: now,
            last_heartbeat_at: None,
            last_exit_at: None,
            last_exit: None,
            last_error: None,
            external_instance_id: None,
        });
    update(worker);
}

/// Register a heartbeat from a separately supervised local Company OS worker.
/// A new opaque process instance is counted as a restart without allowing the
/// sidecar to control any in-process worker entry.
pub fn external_heartbeat(name: &str, instance_id: &str, error: Option<&str>) {
    let now = Utc::now();
    with_worker(name, |worker| {
        if worker
            .external_instance_id
            .as_deref()
            .is_some_and(|known| known != instance_id)
        {
            worker.restart_count = worker.restart_count.saturating_add(1);
            worker.last_exit_at = Some(now);
            worker.last_exit = Some("external worker instance replaced".into());
            worker.last_started_at = now;
        }
        worker.external_instance_id = Some(instance_id.to_string());
        worker.last_heartbeat_at = Some(now);
        worker.state = if error.is_some() {
            "degraded"
        } else {
            "running"
        }
        .into();
        worker.last_error = error.map(ToOwned::to_owned);
    });
}

pub fn heartbeat(name: &str) {
    with_worker(name, |worker| {
        worker.state = "running".into();
        worker.last_heartbeat_at = Some(Utc::now());
        worker.last_error = None;
    });
}

pub fn tick_failed(name: &str, error: impl std::fmt::Display) {
    with_worker(name, |worker| {
        worker.state = "degraded".into();
        worker.last_heartbeat_at = Some(Utc::now());
        worker.last_error = Some(error.to_string());
    });
}

pub fn health_json() -> Value {
    let workers = registry()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let now = Utc::now();
    let values = workers
        .iter()
        .map(|(name, health)| {
            let stale = health
                .last_heartbeat_at
                .is_some_and(|heartbeat| now.signed_duration_since(heartbeat).num_minutes() >= 10);
            (name.clone(), json!({"health":health,"stale":stale}))
        })
        .collect::<serde_json::Map<_, _>>();
    json!({
        "schema":"hsm.worker_supervision.v1",
        "healthy":!values.is_empty() && values.values().all(|value| {
            value["health"]["state"] == "running" && value["stale"] == false
        }),
        "registered_worker_count":values.len(),
        "workers":values,
    })
}

pub fn spawn_supervised_loop<F, Fut>(name: &'static str, factory: F) -> tokio::task::JoinHandle<()>
where
    F: Fn() -> Fut + Send + Sync + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let factory = Arc::new(factory);
    with_worker(name, |worker| {
        worker.state = "starting".into();
    });
    tokio::spawn(async move {
        let mut backoff = Duration::from_secs(1);
        loop {
            with_worker(name, |worker| {
                worker.state = if worker.restart_count == 0 {
                    "starting".into()
                } else {
                    "restarting".into()
                };
                worker.last_started_at = Utc::now();
            });
            let started = std::time::Instant::now();
            let child = tokio::spawn((factory)());
            let exit = match child.await {
                Ok(()) => "worker loop returned unexpectedly".to_string(),
                Err(error) if error.is_panic() => "worker loop panicked".to_string(),
                Err(error) => format!("worker loop join failed: {error}"),
            };
            with_worker(name, |worker| {
                worker.state = "restarting".into();
                worker.restart_count = worker.restart_count.saturating_add(1);
                worker.last_exit_at = Some(Utc::now());
                worker.last_exit = Some(exit.clone());
            });
            let stable_run = started.elapsed() >= Duration::from_secs(30);
            let restart_delay = if stable_run {
                Duration::from_secs(1)
            } else {
                backoff
            };
            tracing::error!(target: "hsm.worker_supervisor", worker=name, %exit, stable_run, backoff_seconds=restart_delay.as_secs(), "background worker exited; restarting");
            tokio::time::sleep(restart_delay).await;
            backoff = if stable_run {
                Duration::from_secs(1)
            } else {
                (backoff * 2).min(Duration::from_secs(30))
            };
        }
    })
}

/// Owns background supervisor handles for the lifetime of the process entry
/// point. Dropping an individual `JoinHandle` detaches it in Tokio, but keeping
/// the handles makes ownership explicit and permits orderly shutdown later.
#[derive(Default)]
pub struct WorkerSupervisor {
    handles: Vec<tokio::task::JoinHandle<()>>,
}

impl WorkerSupervisor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn retain(&mut self, handle: Option<tokio::task::JoinHandle<()>>) {
        if let Some(handle) = handle {
            self.handles.push(handle);
        }
    }

    pub fn retained_workers(&self) -> usize {
        self.handles.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn supervisor_restarts_a_panicked_worker_and_reports_health() {
        let attempts = Arc::new(AtomicUsize::new(0));
        let factory_attempts = attempts.clone();
        let handle = spawn_supervised_loop("supervisor-test-worker", move || {
            let attempts = factory_attempts.clone();
            async move {
                if attempts.fetch_add(1, Ordering::SeqCst) == 0 {
                    panic!("injected worker panic");
                }
                heartbeat("supervisor-test-worker");
                std::future::pending::<()>().await;
            }
        });
        tokio::time::timeout(Duration::from_secs(3), async {
            while attempts.load(Ordering::SeqCst) < 2 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("worker restarted");
        let health = health_json();
        assert_eq!(
            health["workers"]["supervisor-test-worker"]["health"]["restart_count"],
            1
        );
        assert_eq!(
            health["workers"]["supervisor-test-worker"]["health"]["state"],
            "running"
        );
        handle.abort();
    }

    #[tokio::test]
    async fn degraded_tick_is_visible_and_a_heartbeat_recovers_health() {
        tick_failed("supervisor-degraded-test", "injected failure");
        let degraded = health_json();
        assert_eq!(
            degraded["workers"]["supervisor-degraded-test"]["health"]["state"],
            "degraded"
        );
        assert_eq!(
            degraded["workers"]["supervisor-degraded-test"]["health"]["last_error"],
            "injected failure"
        );

        heartbeat("supervisor-degraded-test");
        let recovered = health_json();
        assert_eq!(
            recovered["workers"]["supervisor-degraded-test"]["health"]["state"],
            "running"
        );
        assert!(recovered["workers"]["supervisor-degraded-test"]["health"]["last_error"].is_null());
    }

    #[test]
    fn external_worker_instance_rotation_is_visible_as_a_restart() {
        external_heartbeat("external-supervisor-test", "instance-a", None);
        external_heartbeat("external-supervisor-test", "instance-b", None);
        let health = health_json();
        assert_eq!(
            health["workers"]["external-supervisor-test"]["health"]["restart_count"],
            1
        );
        assert_eq!(
            health["workers"]["external-supervisor-test"]["health"]["external_instance_id"],
            "instance-b"
        );
    }
}
