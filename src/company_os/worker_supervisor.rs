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
pub struct SupervisionPolicy {
    kind: &'static str,
    heartbeat_timeout_seconds: Option<u64>,
    progress_timeout_seconds: Option<u64>,
    required: bool,
}

impl SupervisionPolicy {
    pub fn periodic(expected_interval: Duration) -> Self {
        let timeout_seconds = expected_interval.as_secs().saturating_mul(2).max(30);
        Self {
            kind: "periodic",
            heartbeat_timeout_seconds: Some(timeout_seconds),
            progress_timeout_seconds: Some(timeout_seconds),
            required: true,
        }
    }

    pub fn event_driven() -> Self {
        Self {
            kind: "event_driven",
            heartbeat_timeout_seconds: None,
            progress_timeout_seconds: None,
            required: true,
        }
    }

    fn external() -> Self {
        Self {
            kind: "external",
            heartbeat_timeout_seconds: Some(600),
            progress_timeout_seconds: Some(600),
            required: true,
        }
    }
}

impl Default for SupervisionPolicy {
    fn default() -> Self {
        Self::periodic(Duration::from_secs(300))
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct WorkerProgress {
    progress_marker: &'static str,
    task_id: Option<uuid::Uuid>,
    run_id: Option<uuid::Uuid>,
    attempt: Option<u64>,
    checkpoint_id: Option<uuid::Uuid>,
    source_trace_id: Option<uuid::Uuid>,
    event_cursor: Option<i64>,
}

impl WorkerProgress {
    /// Start a bounded progress observation. Markers are static reason codes,
    /// never caller-supplied summaries, because health is publicly readable.
    pub fn new(progress_marker: &'static str) -> Self {
        Self {
            progress_marker,
            task_id: None,
            run_id: None,
            attempt: None,
            checkpoint_id: None,
            source_trace_id: None,
            event_cursor: None,
        }
    }

    pub fn task(mut self, task_id: uuid::Uuid) -> Self {
        self.task_id = Some(task_id);
        self
    }

    pub fn run(mut self, run_id: uuid::Uuid) -> Self {
        self.run_id = Some(run_id);
        self
    }

    pub fn attempt(mut self, attempt: u64) -> Self {
        self.attempt = Some(attempt);
        self
    }

    pub fn durable_checkpoint(mut self, checkpoint_id: uuid::Uuid) -> Self {
        self.checkpoint_id = Some(checkpoint_id);
        self
    }

    pub fn related_trace(mut self, source_trace_id: uuid::Uuid) -> Self {
        self.source_trace_id = Some(source_trace_id);
        self
    }

    pub fn event_cursor(mut self, event_cursor: i64) -> Self {
        self.event_cursor = Some(event_cursor);
        self
    }
}

#[derive(Clone, Debug, Serialize)]
struct WorkerHealth {
    state: String,
    #[serde(skip)]
    policy: SupervisionPolicy,
    #[serde(skip)]
    generation: u64,
    restart_count: u64,
    registered_at: DateTime<Utc>,
    last_started_at: DateTime<Utc>,
    last_heartbeat_at: Option<DateTime<Utc>>,
    #[serde(skip)]
    last_success_at: Option<DateTime<Utc>>,
    #[serde(skip)]
    last_failure_at: Option<DateTime<Utc>>,
    last_exit_at: Option<DateTime<Utc>>,
    last_exit: Option<String>,
    last_error: Option<String>,
    external_instance_id: Option<String>,
    #[serde(skip)]
    successful_ticks: u64,
    #[serde(skip)]
    failed_ticks: u64,
    #[serde(skip)]
    consecutive_failures: u64,
    #[serde(skip)]
    current_backoff_seconds: u64,
    #[serde(skip)]
    next_restart_at: Option<DateTime<Utc>>,
    #[serde(skip)]
    last_execution: Option<WorkerProgress>,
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
            policy: SupervisionPolicy::default(),
            generation: 1,
            restart_count: 0,
            registered_at: now,
            last_started_at: now,
            last_heartbeat_at: None,
            last_success_at: None,
            last_failure_at: None,
            last_exit_at: None,
            last_exit: None,
            last_error: None,
            external_instance_id: None,
            successful_ticks: 0,
            failed_ticks: 0,
            consecutive_failures: 0,
            current_backoff_seconds: 0,
            next_restart_at: None,
            last_execution: None,
            wakes_by_notify: 0,
            wakes_by_backstop: 0,
        });
    update(worker);
}

pub fn configure_supervision(name: &str, policy: SupervisionPolicy) {
    with_worker(name, |worker| worker.policy = policy);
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
    configure_supervision(name, SupervisionPolicy::periodic(backstop));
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
        worker.policy = SupervisionPolicy::external();
        if worker
            .external_instance_id
            .as_deref()
            .is_some_and(|known| known != instance_id)
        {
            worker.restart_count = worker.restart_count.saturating_add(1);
            worker.generation = worker.generation.saturating_add(1);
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
        if error.is_some() {
            worker.last_failure_at = Some(now);
            worker.failed_ticks = worker.failed_ticks.saturating_add(1);
            worker.consecutive_failures = worker.consecutive_failures.saturating_add(1);
        } else {
            worker.last_success_at = Some(now);
            worker.successful_ticks = worker.successful_ticks.saturating_add(1);
            worker.consecutive_failures = 0;
        }
    });
}

pub fn heartbeat(name: &str) {
    with_worker(name, |worker| {
        let now = Utc::now();
        worker.state = "running".into();
        worker.last_heartbeat_at = Some(now);
        worker.last_success_at = Some(now);
        worker.successful_ticks = worker.successful_ticks.saturating_add(1);
        worker.consecutive_failures = 0;
        worker.last_error = None;
    });
}

pub fn heartbeat_with_progress(name: &str, progress: WorkerProgress) {
    with_worker(name, |worker| {
        let now = Utc::now();
        worker.state = "running".into();
        worker.last_heartbeat_at = Some(now);
        worker.last_success_at = Some(now);
        worker.successful_ticks = worker.successful_ticks.saturating_add(1);
        worker.consecutive_failures = 0;
        worker.last_error = None;
        worker.last_execution = Some(progress);
    });
}

pub fn tick_failed(name: &str, error: impl std::fmt::Display) {
    with_worker(name, |worker| {
        let now = Utc::now();
        worker.state = "degraded".into();
        worker.last_heartbeat_at = Some(now);
        worker.last_failure_at = Some(now);
        worker.failed_ticks = worker.failed_ticks.saturating_add(1);
        worker.consecutive_failures = worker.consecutive_failures.saturating_add(1);
        worker.last_error = Some(error.to_string());
    });
}

pub fn health_json() -> Value {
    let workers = registry()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let observed_at = Utc::now();
    let values = workers
        .iter()
        .map(|(name, health)| {
            let stale = health.last_heartbeat_at.is_some_and(|heartbeat| {
                health
                    .policy
                    .heartbeat_timeout_seconds
                    .is_some_and(|timeout| {
                        observed_at
                            .signed_duration_since(heartbeat)
                            .num_seconds()
                            >= i64::try_from(timeout).unwrap_or(i64::MAX)
                    })
            });
            let liveness_status = if health.state == "stopped" {
                "stopped"
            } else if stale {
                "stale"
            } else if health.last_heartbeat_at.is_some() {
                "alive"
            } else {
                "starting"
            };
            let ready = health.state == "running" && !stale;
            let readiness_reason = if ready {
                Value::Null
            } else if stale {
                json!("heartbeat_expired")
            } else {
                json!(match health.state.as_str() {
                    "degraded" => "failed_tick",
                    "stopped" => "supervisor_stopped",
                    "restarting" => "restart_backoff",
                    "starting" => "startup_incomplete",
                    _ => "state_not_ready",
                })
            };
            let progress_stalled = health.last_success_at.is_some_and(|last_success| {
                health
                    .policy
                    .progress_timeout_seconds
                    .is_some_and(|timeout| {
                        observed_at
                            .signed_duration_since(last_success)
                            .num_seconds()
                            >= i64::try_from(timeout).unwrap_or(i64::MAX)
                    })
            });
            let progress_status = if progress_stalled {
                "stalled"
            } else if health.consecutive_failures > 0 {
                "failing"
            } else if health.last_success_at.is_some() {
                "progressing"
            } else {
                "pending"
            };
            let heartbeat_expires_at = health
                .last_heartbeat_at
                .zip(health.policy.heartbeat_timeout_seconds)
                .and_then(|(heartbeat, timeout)| {
                    chrono::Duration::try_seconds(i64::try_from(timeout).ok()?)
                        .map(|duration| heartbeat + duration)
                });
            (
                name.clone(),
                json!({
                    "identity": {
                        "logical_worker_id": name,
                        "instance_id": health.external_instance_id,
                        "supervisor_id": "company-os-process",
                        "parent_worker_id": null,
                        "generation": health.generation,
                        "kind": if health.external_instance_id.is_some() { "external" } else { "in_process" },
                        "desired_state": "running",
                        "observed_state": health.state
                    },
                    "liveness": {
                        "status": liveness_status,
                        "last_heartbeat_at": health.last_heartbeat_at,
                        "heartbeat_timeout_seconds": health.policy.heartbeat_timeout_seconds,
                        "expires_at": heartbeat_expires_at,
                        "expired": stale
                    },
                    "readiness": {
                        "ready": ready,
                        "reason": readiness_reason
                    },
                    "progress": {
                        "status": progress_status,
                        "last_success_at": health.last_success_at,
                        "last_failure_at": health.last_failure_at,
                        "successful_ticks": health.successful_ticks,
                        "failed_ticks": health.failed_ticks,
                        "consecutive_failures": health.consecutive_failures,
                        "stalled": progress_stalled,
                        "progress_timeout_seconds": health.policy.progress_timeout_seconds
                    },
                    "recovery": {
                        "restart_count": health.restart_count,
                        "consecutive_failures": health.consecutive_failures,
                        "current_backoff_seconds": health.current_backoff_seconds,
                        "next_restart_at": health.next_restart_at,
                        "max_backoff_seconds": 30,
                        "circuit_breaker": {
                            "supported": false,
                            "state": "unsupported"
                        }
                    },
                    "capabilities": {
                        "fenced_lease": false,
                        "durable_checkpoint": health.last_execution.as_ref().is_some_and(|execution| execution.checkpoint_id.is_some()),
                        "source_trace_reference": health.last_execution.as_ref().is_some_and(|execution| execution.source_trace_id.is_some()),
                        "trace_context": false,
                        "resource_budgets": false,
                        "dependency_health": false,
                        "slo_evaluation": false
                    },
                    "execution": health.last_execution.as_ref().map(|execution| json!({
                        "semantics": "last_observed_progress",
                        "progress_marker": execution.progress_marker,
                        "task_id": execution.task_id,
                        "run_id": execution.run_id,
                        "attempt": execution.attempt,
                        "checkpoint_id": execution.checkpoint_id,
                        "source_trace_id": execution.source_trace_id,
                        "event_cursor": execution.event_cursor
                    })),
                    "policy": health.policy,
                    "health": health,
                    "stale": stale
                }),
            )
        })
        .collect::<serde_json::Map<_, _>>();
    let mut aggregate_status = if values.is_empty() {
        "unhealthy"
    } else {
        "healthy"
    };
    let mut failing_workers = Vec::new();
    let mut reasons = Vec::new();
    if values.is_empty() {
        reasons.push(json!({
            "code": "no_workers_registered",
            "message": "no supervised workers are registered"
        }));
    }
    for (name, value) in &values {
        let state = value["health"]["state"].as_str().unwrap_or("unknown");
        let stale = value["stale"].as_bool().unwrap_or(true);
        let reason = if stale {
            aggregate_status = "unhealthy";
            Some((
                "worker_stale",
                "worker heartbeat exceeded its policy deadline",
            ))
        } else {
            match state {
                "running" => None,
                "degraded" => {
                    if aggregate_status == "healthy" {
                        aggregate_status = "degraded";
                    }
                    Some(("worker_degraded", "worker reported a failed tick"))
                }
                "starting" => {
                    if aggregate_status == "healthy" {
                        aggregate_status = "degraded";
                    }
                    Some(("worker_starting", "worker has not completed startup"))
                }
                "restarting" => {
                    if aggregate_status == "healthy" {
                        aggregate_status = "degraded";
                    }
                    Some(("worker_restarting", "worker is waiting to restart"))
                }
                "stopped" => {
                    aggregate_status = "unhealthy";
                    Some(("worker_stopped", "worker supervisor is stopped"))
                }
                _ => {
                    aggregate_status = "unhealthy";
                    Some(("worker_state_unknown", "worker state is not recognized"))
                }
            }
        };
        if let Some((code, message)) = reason {
            failing_workers.push(name.clone());
            reasons.push(json!({
                "code": code,
                "worker_id": name,
                "message": message
            }));
        }
    }
    json!({
        "schema":"hsm.worker_supervision.v2",
        "observed_at":observed_at,
        "status":aggregate_status,
        "healthy":aggregate_status == "healthy",
        "policy":{
            "schema":"hsm.worker_supervision.policy.v1",
            "default_heartbeat_timeout_seconds":600,
            "full_history":"referenced_not_embedded"
        },
        "failing_workers":failing_workers,
        "reasons":reasons,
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
                worker.current_backoff_seconds = 0;
                worker.next_restart_at = None;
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
            let stable_run = started.elapsed() >= Duration::from_secs(30);
            let restart_delay = if stable_run {
                Duration::from_secs(1)
            } else {
                backoff
            };
            with_worker(name, |worker| {
                let now = Utc::now();
                worker.state = "restarting".into();
                worker.restart_count = worker.restart_count.saturating_add(1);
                worker.generation = worker.generation.saturating_add(1);
                worker.last_exit_at = Some(now);
                worker.last_exit = Some(exit.clone());
                worker.current_backoff_seconds = restart_delay.as_secs();
                worker.next_restart_at = chrono::Duration::from_std(restart_delay)
                    .ok()
                    .map(|delay| now + delay);
            });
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
        tick_failed("supervisor-degraded-test", "injected failure repeated");
        let degraded = health_json();
        assert_eq!(degraded["healthy"], false);
        assert_eq!(
            degraded["workers"]["supervisor-degraded-test"]["health"]["state"],
            "degraded"
        );
        assert_eq!(
            degraded["workers"]["supervisor-degraded-test"]["health"]["last_error"],
            "injected failure repeated"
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
    fn health_projection_explains_aggregate_verdict_with_stable_policy() {
        let name = "supervisor-contract-degraded-test";
        tick_failed(name, "contract failure");

        let health = health_json();

        assert_eq!(health["schema"], "hsm.worker_supervision.v2");
        assert!(health["observed_at"].is_string());
        assert_ne!(health["status"], "healthy");
        assert_eq!(health["healthy"], false);
        assert_eq!(
            health["policy"]["schema"],
            "hsm.worker_supervision.policy.v1"
        );
        assert_eq!(health["policy"]["default_heartbeat_timeout_seconds"], 600);
        assert!(health["failing_workers"]
            .as_array()
            .is_some_and(|workers| workers.iter().any(|worker| worker == name)));
        assert!(health["reasons"]
            .as_array()
            .is_some_and(|reasons| reasons.iter().any(|reason| reason
                == &json!({
                    "code": "worker_degraded",
                    "worker_id": name,
                    "message": "worker reported a failed tick"
                }))));
        assert!(health["workers"][name]["health"].is_object());
    }

    #[test]
    fn health_projection_separates_worker_operational_signals() {
        let name = "supervisor-contract-signals-test";
        tick_failed(name, "first failure");
        tick_failed(name, "second failure");

        let worker = health_json()["workers"][name].clone();

        assert_eq!(worker["identity"]["logical_worker_id"], name);
        assert_eq!(worker["identity"]["supervisor_id"], "company-os-process");
        assert_eq!(worker["identity"]["generation"], 1);
        assert_eq!(worker["liveness"]["status"], "alive");
        assert_eq!(worker["liveness"]["heartbeat_timeout_seconds"], 600);
        assert_eq!(worker["liveness"]["expired"], false);
        assert_eq!(worker["readiness"]["ready"], false);
        assert_eq!(worker["readiness"]["reason"], "failed_tick");
        assert_eq!(worker["progress"]["successful_ticks"], 0);
        assert_eq!(worker["progress"]["failed_ticks"], 2);
        assert_eq!(worker["progress"]["consecutive_failures"], 2);
        assert!(worker["progress"]["last_failure_at"].is_string());
        assert_eq!(worker["recovery"]["restart_count"], 0);
        assert_eq!(worker["recovery"]["max_backoff_seconds"], 30);
        assert_eq!(worker["recovery"]["circuit_breaker"]["supported"], false);
        assert_eq!(worker["capabilities"]["fenced_lease"], false);
        assert_eq!(worker["capabilities"]["durable_checkpoint"], false);
        assert_eq!(worker["capabilities"]["trace_context"], false);
        assert_eq!(worker["health"]["last_error"], "second failure");
        assert_eq!(worker["stale"], false);
    }

    #[test]
    fn health_projection_publishes_worker_specific_deadlines() {
        let periodic_name = "supervisor-contract-hourly-test";
        configure_supervision(
            periodic_name,
            SupervisionPolicy::periodic(Duration::from_secs(60 * 60)),
        );
        heartbeat(periodic_name);
        let event_name = "supervisor-contract-event-test";
        configure_supervision(event_name, SupervisionPolicy::event_driven());

        let health = health_json();
        let periodic = &health["workers"][periodic_name];
        let event = &health["workers"][event_name];

        assert_eq!(periodic["policy"]["kind"], "periodic");
        assert_eq!(periodic["policy"]["heartbeat_timeout_seconds"], 7200);
        assert_eq!(periodic["policy"]["progress_timeout_seconds"], 7200);
        assert_eq!(periodic["liveness"]["heartbeat_timeout_seconds"], 7200);
        assert_eq!(periodic["stale"], false);
        assert_eq!(event["policy"]["kind"], "event_driven");
        assert!(event["policy"]["heartbeat_timeout_seconds"].is_null());
        assert!(event["liveness"]["heartbeat_timeout_seconds"].is_null());
        assert_eq!(event["stale"], false);
    }

    #[test]
    fn progress_heartbeat_exposes_typed_execution_references() {
        let name = "supervisor-contract-progress-test";
        let task_id = uuid::Uuid::parse_str("11111111-1111-4111-8111-111111111111").unwrap();
        let run_id = uuid::Uuid::parse_str("22222222-2222-4222-8222-222222222222").unwrap();
        let checkpoint_id = uuid::Uuid::parse_str("33333333-3333-4333-8333-333333333333").unwrap();
        let source_trace_id =
            uuid::Uuid::parse_str("44444444-4444-4444-8444-444444444444").unwrap();
        heartbeat_with_progress(
            name,
            WorkerProgress::new("wait_condition_evaluated")
                .task(task_id)
                .run(run_id)
                .attempt(3)
                .durable_checkpoint(checkpoint_id)
                .related_trace(source_trace_id)
                .event_cursor(17),
        );

        let worker = health_json()["workers"][name].clone();

        assert_eq!(
            worker["execution"]["progress_marker"],
            "wait_condition_evaluated"
        );
        assert_eq!(worker["execution"]["task_id"], task_id.to_string());
        assert_eq!(worker["execution"]["run_id"], run_id.to_string());
        assert_eq!(worker["execution"]["attempt"], 3);
        assert_eq!(
            worker["execution"]["checkpoint_id"],
            checkpoint_id.to_string()
        );
        assert_eq!(
            worker["execution"]["source_trace_id"],
            source_trace_id.to_string()
        );
        assert_eq!(worker["execution"]["event_cursor"], 17);
        assert_eq!(worker["capabilities"]["durable_checkpoint"], true);
        assert_eq!(worker["capabilities"]["source_trace_reference"], true);
        assert_eq!(worker["capabilities"]["trace_context"], false);
        assert_eq!(worker["capabilities"]["fenced_lease"], false);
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
