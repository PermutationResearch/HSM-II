//! Owned supervision for unattended Company OS background loops.
//!
//! A loop runs inside a child task so a panic is observable by its supervisor.
//! The supervisor restarts it with bounded exponential backoff and exposes a
//! process-local health projection used by `/api/company/health`.

use chrono::{DateTime, Utc};
use futures::FutureExt;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::Notify;

struct SupervisorHealthGuard {
    name: &'static str,
}

impl Drop for SupervisorHealthGuard {
    fn drop(&mut self) {
        with_worker(self.name, |worker| {
            worker.state = "stopped".into();
            worker.last_exit_at = Some(Utc::now());
            worker.last_exit = Some("worker supervisor stopped".into());
        });
    }
}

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
    /// Ticks entered because a wake arrived (see [`wait_for_work`]).
    wakes_by_notify: u64,
    /// Ticks entered because the backstop interval elapsed with no wake.
    ///
    /// Reported next to `wakes_by_notify` because the two together are the
    /// only evidence that the wake path is alive: a loop whose notifications
    /// silently stopped arriving still ticks on the backstop and is otherwise
    /// indistinguishable from a healthy one.
    wakes_by_backstop: u64,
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
            wakes_by_notify: 0,
            wakes_by_backstop: 0,
        });
    update(worker);
}

/// Per-worker wake handles, kept out of [`WorkerHealth`] so that projection
/// stays a plain serializable snapshot.
fn wake_registry() -> &'static Mutex<BTreeMap<String, Arc<Notify>>> {
    static WAKES: OnceLock<Mutex<BTreeMap<String, Arc<Notify>>>> = OnceLock::new();
    WAKES.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn wake_handle(name: &str) -> Arc<Notify> {
    wake_registry()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .entry(name.to_string())
        .or_insert_with(|| Arc::new(Notify::new()))
        .clone()
}

/// Why a loop stopped waiting. Returned so a caller can log the distinction and
/// so the health projection can count the two separately.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WakeReason {
    /// Something published work for this worker.
    Notified,
    /// The backstop interval elapsed with no wake.
    Backstop,
}

/// Signal that `name` has work waiting, so its next wait returns immediately.
///
/// This is edge-triggered but **not** lossy against a busy loop: the underlying
/// permit is stored when no waiter is parked, so a wake that lands while the
/// worker is mid-tick is consumed by the wait that follows. That is the whole
/// reason this uses `notify_one` rather than `notify_waiters`, which drops
/// signals that arrive with nobody parked — the exact race an insert-then-wake
/// producer would hit against a worker still draining the previous batch.
///
/// A wake is an optimization, never a guarantee: see [`wait_for_work`].
pub fn wake(name: &str) {
    wake_handle(name).notify_one();
}

/// Park until this worker has work or `backstop` elapses.
///
/// Replaces a bare `sleep(interval)` at the bottom of a supervised loop. The
/// interval is retained deliberately rather than removed: PostgreSQL `NOTIFY`
/// is fire-and-forget and is dropped outright when no session is listening, so
/// a dropped connection between the producer's commit and the listener's
/// reconnect loses the signal permanently. The backstop is what converts that
/// from a stalled queue into added latency, and it is why lengthening these
/// intervals is a separate decision from introducing the wake.
pub async fn wait_for_work(name: &'static str, backstop: Duration) -> WakeReason {
    let handle = wake_handle(name);
    let reason = tokio::select! {
        () = handle.notified() => WakeReason::Notified,
        () = tokio::time::sleep(backstop) => WakeReason::Backstop,
    };
    with_worker(name, |worker| match reason {
        WakeReason::Notified => {
            worker.wakes_by_notify = worker.wakes_by_notify.saturating_add(1);
        }
        WakeReason::Backstop => {
            worker.wakes_by_backstop = worker.wakes_by_backstop.saturating_add(1);
        }
    });
    reason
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
        let _health_guard = SupervisorHealthGuard { name };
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
            // Poll the worker inside its owner rather than spawning a nested
            // task. This still catches a panicking loop, while cancellation of
            // the supervisor now drops the worker future synchronously—there
            // is no child JoinHandle that Tokio could silently detach.
            let exit = match AssertUnwindSafe((factory)()).catch_unwind().await {
                Ok(()) => "worker loop returned unexpectedly".to_string(),
                Err(_) => "worker loop panicked".to_string(),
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

    /// Stop every owned supervisor and await cancellation. Worker futures run
    /// inside their supervisor future, so a completed join proves the loop was
    /// dropped instead of detached.
    pub async fn shutdown(&mut self) -> usize {
        let handles = std::mem::take(&mut self.handles);
        let stopped = handles.len();
        for handle in &handles {
            handle.abort();
        }
        for handle in handles {
            let _ = handle.await;
        }
        stopped
    }
}

impl Drop for WorkerSupervisor {
    fn drop(&mut self) {
        for handle in &self.handles {
            handle.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    struct DropSignal(Arc<AtomicBool>);

    impl Drop for DropSignal {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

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

    #[tokio::test]
    async fn owned_shutdown_drops_worker_future_before_returning() {
        let started = Arc::new(AtomicBool::new(false));
        let dropped = Arc::new(AtomicBool::new(false));
        let factory_started = started.clone();
        let factory_dropped = dropped.clone();
        let mut supervisor = WorkerSupervisor::new();
        supervisor.retain(Some(spawn_supervised_loop(
            "supervisor-shutdown-test",
            move || {
                let started = factory_started.clone();
                let dropped = factory_dropped.clone();
                async move {
                    let _drop_signal = DropSignal(dropped);
                    started.store(true, Ordering::SeqCst);
                    heartbeat("supervisor-shutdown-test");
                    std::future::pending::<()>().await;
                }
            },
        )));
        tokio::time::timeout(Duration::from_secs(1), async {
            while !started.load(Ordering::SeqCst) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("worker future started");

        assert_eq!(supervisor.shutdown().await, 1);
        assert_eq!(supervisor.retained_workers(), 0);
        tokio::time::timeout(Duration::from_secs(1), async {
            while !dropped.load(Ordering::SeqCst) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("worker future was cancelled");
        assert_eq!(
            health_json()["workers"]["supervisor-shutdown-test"]["health"]["state"],
            "stopped"
        );
    }

    /// The load-bearing race for insert-then-wake producers: a wake published
    /// while the worker is still draining the previous batch must be consumed
    /// by the *next* wait, not dropped. If this regresses (typically by
    /// switching to `notify_waiters`), the symptom is not a stall but a silent
    /// latency cliff — the work is picked up a whole backstop interval late,
    /// which looks exactly like the polling behaviour this replaced.
    #[tokio::test]
    async fn a_wake_published_with_no_waiter_parked_is_not_lost() {
        let name = "wake-test-no-waiter";
        wake(name);
        let reason = tokio::time::timeout(
            Duration::from_millis(250),
            wait_for_work(name, Duration::from_secs(30)),
        )
        .await
        .expect("a wake published before the wait must satisfy it immediately");
        assert_eq!(reason, WakeReason::Notified);
        assert_eq!(
            health_json()["workers"][name]["health"]["wakes_by_notify"],
            1
        );
    }

    #[tokio::test]
    async fn the_backstop_still_fires_when_no_wake_arrives() {
        let name = "wake-test-backstop";
        let reason = wait_for_work(name, Duration::from_millis(20)).await;
        assert_eq!(reason, WakeReason::Backstop);
        let health = health_json();
        assert_eq!(health["workers"][name]["health"]["wakes_by_backstop"], 1);
        assert_eq!(health["workers"][name]["health"]["wakes_by_notify"], 0);
    }

    /// A wake targets exactly one worker. Cross-waking would make an idle
    /// loop's counters look healthy while its own producer was silent.
    #[tokio::test]
    async fn a_wake_does_not_leak_to_another_worker() {
        let woken = "wake-test-target";
        let bystander = "wake-test-bystander";
        wake(woken);
        assert_eq!(
            wait_for_work(bystander, Duration::from_millis(20)).await,
            WakeReason::Backstop
        );
        assert_eq!(
            wait_for_work(woken, Duration::from_millis(20)).await,
            WakeReason::Notified
        );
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
