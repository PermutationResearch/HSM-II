//! Removable asupersync cancellation/drain bridge for Company OS workers.
//!
//! This crate deliberately sits outside the stable workspace member set:
//! asupersync 0.3.x requires nightly. The root crate enables it only through
//! `asupersync-runtime`; stable Tokio remains the default runtime.
//!
//! Cargo treats this directory as a workspace member even though it is listed
//! in `exclude`, because the root manifest depends on it by path. Without the
//! crate-level gate below, every default `cargo check --workspace` would pull
//! asupersync (and its sysinfo 0.39.x -> rustc 1.95 floor) into the resolve,
//! which is exactly the floor raise the root manifest promises not to make.
//! With the gate, the default build sees an empty crate and the floor only
//! applies under `asupersync-runtime`.
#![cfg(feature = "runtime")]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use asupersync::Cx;
use asupersync::runtime::{Runtime, RuntimeBuilder};
use asupersync::types::CancelKind;
use tokio::sync::oneshot;
use uuid::Uuid;

pub mod spork_worker_model;

const REGISTRATION_TIMEOUT: Duration = Duration::from_secs(5);
/// Quiescence-poll interval after the region task has already finalized.
///
/// This is the only remaining poll in the drain path, and it exists because
/// upstream exposes `Runtime::is_quiescent()` but no blocking wait for it. It
/// was 2ms, which quantised every drain measurement to multiples of 2ms and
/// showed up as a ~116x p99 "regression" against Tokio in the held-out
/// comparison — the adapter's own sleep, not the runtime's cost.
const DRAIN_POLL: Duration = Duration::from_micros(25);
const DEFAULT_MAX_CONCURRENT_REGIONS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsupersyncCancellationSource {
    External,
    Deadline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AsupersyncAdmissionSnapshot {
    pub capacity: usize,
    pub in_use: usize,
    pub max_observed: usize,
}

#[derive(Debug, Default)]
struct AdmissionState {
    in_use: usize,
    max_observed: usize,
}

#[derive(Debug)]
struct AdmissionInner {
    capacity: usize,
    state: Mutex<AdmissionState>,
    available: Condvar,
}

/// Cloneable, bounded admission authority for candidate worker regions.
#[derive(Debug, Clone)]
pub struct AsupersyncAdmissionPool {
    inner: Arc<AdmissionInner>,
}

impl AsupersyncAdmissionPool {
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        assert!(
            capacity > 0,
            "asupersync admission capacity must be non-zero"
        );
        Self {
            inner: Arc::new(AdmissionInner {
                capacity,
                state: Mutex::new(AdmissionState::default()),
                available: Condvar::new(),
            }),
        }
    }

    fn acquire(&self, timeout: Duration) -> Result<AdmissionPermit, String> {
        let deadline = Instant::now() + timeout;
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        loop {
            if state.in_use < self.inner.capacity {
                state.in_use += 1;
                state.max_observed = state.max_observed.max(state.in_use);
                return Ok(AdmissionPermit {
                    inner: Arc::clone(&self.inner),
                });
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(format!(
                    "asupersync candidate admission timed out at capacity {}",
                    self.inner.capacity
                ));
            }
            let (next, timed_out) = self
                .inner
                .available
                .wait_timeout(state, remaining)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state = next;
            if timed_out.timed_out() && state.in_use >= self.inner.capacity {
                return Err(format!(
                    "asupersync candidate admission timed out at capacity {}",
                    self.inner.capacity
                ));
            }
        }
    }

    #[must_use]
    pub fn snapshot(&self) -> AsupersyncAdmissionSnapshot {
        let state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        AsupersyncAdmissionSnapshot {
            capacity: self.inner.capacity,
            in_use: state.in_use,
            max_observed: state.max_observed,
        }
    }
}

#[derive(Debug)]
struct AdmissionPermit {
    inner: Arc<AdmissionInner>,
}

impl Drop for AdmissionPermit {
    fn drop(&mut self) {
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        debug_assert!(state.in_use > 0, "admission permit underflow");
        state.in_use = state.in_use.saturating_sub(1);
        drop(state);
        self.inner.available.notify_one();
    }
}

fn default_admission_pool() -> AsupersyncAdmissionPool {
    static POOL: OnceLock<AsupersyncAdmissionPool> = OnceLock::new();
    POOL.get_or_init(|| AsupersyncAdmissionPool::new(DEFAULT_MAX_CONCURRENT_REGIONS))
        .clone()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerRegionOutcome {
    Completed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsupersyncDrainReport {
    pub region_id: Uuid,
    pub upstream_region_id: String,
    pub outcome: WorkerRegionOutcome,
    pub external_cleanup_confirmed: bool,
    pub runtime_quiescent: bool,
    pub admission_capacity: usize,
    pub max_concurrent_regions: usize,
    pub deadline_triggered: bool,
}

#[derive(Clone)]
pub struct AsupersyncCancellationHandle {
    cx: Cx,
    /// Notifies the observer of the *first* cancellation and its source.
    ///
    /// The region task used to discover cancellation by polling
    /// `cx.is_cancel_requested()` in a `yield_now()` loop, which spun the
    /// scheduler for the whole lifetime of every worker. The canceller already
    /// knows it cancelled, so it reports the source directly and the task can
    /// park instead of spin.
    notify: Arc<Mutex<Option<oneshot::Sender<AsupersyncCancellationSource>>>>,
}

impl AsupersyncCancellationHandle {
    pub fn request_cancel(&self) {
        self.cx.cancel_with(
            CancelKind::User,
            Some("Company OS worker cancellation requested"),
        );
        self.announce(AsupersyncCancellationSource::External);
    }

    fn request_deadline(&self) {
        self.cx.cancel_with(
            CancelKind::Timeout,
            Some("Company OS worker execution deadline reached"),
        );
        self.announce(AsupersyncCancellationSource::Deadline);
    }

    fn announce(&self, source: AsupersyncCancellationSource) {
        let sender = self
            .notify
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(sender) = sender {
            let _ = sender.send(source);
        }
    }
}

/// One owned upstream region task bridged to an external worker lifecycle.
///
/// Each admitted worker gets a fresh runtime and Company OS region identity;
/// cancellation and cleanup evidence cannot cross task/run boundaries.
pub struct AsupersyncWorkerRegion {
    runtime: Runtime,
    region_id: Uuid,
    upstream_region_id: String,
    cancellation: AsupersyncCancellationHandle,
    cancel_rx: Option<oneshot::Receiver<AsupersyncCancellationSource>>,
    cleanup_tx: Option<oneshot::Sender<()>>,
    finalized_rx: Receiver<WorkerRegionOutcome>,
    admission_pool: AsupersyncAdmissionPool,
    _admission_permit: AdmissionPermit,
    deadline_triggered: Arc<AtomicBool>,
    deadline_stop_tx: Option<SyncSender<()>>,
    deadline_thread: Option<JoinHandle<()>>,
}

/// Cooperative cancellation shared by all futures in an owned candidate
/// workload. The futures themselves execute on Asupersync; the small atomic
/// token is the canonical operation's cancellation boundary and keeps the
/// workload independent from Tokio.
#[derive(Debug, Clone)]
pub struct OwnedCancellation {
    requested: Arc<AtomicBool>,
}

impl OwnedCancellation {
    #[must_use]
    pub fn is_requested(&self) -> bool {
        self.requested.load(Ordering::Acquire)
    }

    pub fn request_cancel(&self) {
        self.requested.store(true, Ordering::Release);
    }
}

/// A candidate-owned task group. Unlike `AsupersyncWorkerRegion`, which is a
/// lifecycle bridge for an external executor, this type creates and owns the
/// measured futures on the upstream Asupersync scheduler itself. It is kept
/// deliberately small so the benchmark can use it without changing the
/// production Tokio default.
pub struct OwnedTaskGroup<T = ()> {
    runtime: Runtime,
    cancellation: OwnedCancellation,
    completion_tx: Option<Sender<Result<T, String>>>,
    completion_rx: Receiver<Result<T, String>>,
    task_count: usize,
}

impl<T: Send + 'static> OwnedTaskGroup<T> {
    /// Create an empty owned workload group on a real Asupersync runtime.
    pub fn new() -> Result<Self, String> {
        let runtime = RuntimeBuilder::new()
            .worker_threads(1)
            .thread_name_prefix("hsm-asupersync-owned-workload")
            .build()
            .map_err(|error| format!("build owned workload runtime: {error}"))?;
        let (completion_tx, completion_rx) = mpsc::channel();
        Ok(Self {
            runtime,
            cancellation: OwnedCancellation {
                requested: Arc::new(AtomicBool::new(false)),
            },
            completion_tx: Some(completion_tx),
            completion_rx,
            task_count: 0,
        })
    }

    /// Spawn one future owned by this group's Asupersync runtime.
    pub fn spawn<F, Fut>(&mut self, future: F) -> Result<(), String>
    where
        F: FnOnce(Cx, OwnedCancellation) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<T, String>> + Send + 'static,
    {
        let completion_tx = self
            .completion_tx
            .as_ref()
            .expect("owned task group completion channel is open")
            .clone();
        let cancellation = self.cancellation.clone();
        self.runtime
            .handle()
            .try_spawn_with_cx(move |cx| async move {
                let result = future(cx, cancellation).await;
                let _ = completion_tx.send(result);
            })
            .map_err(|error| format!("spawn owned workload task: {error}"))?;
        self.task_count += 1;
        Ok(())
    }

    #[must_use]
    pub fn cancellation(&self) -> OwnedCancellation {
        self.cancellation.clone()
    }

    /// Wait for every owned task and require the upstream runtime to quiesce.
    pub fn join(mut self, timeout: Duration) -> Result<Vec<T>, String> {
        drop(self.completion_tx.take());
        let mut first_error = None;
        let mut outputs = Vec::with_capacity(self.task_count);
        for _ in 0..self.task_count {
            let result = self
                .completion_rx
                .recv_timeout(timeout)
                .map_err(|error| format!("owned workload did not complete: {error}"))?;
            match result {
                Ok(output) => outputs.push(output),
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
        let deadline = Instant::now() + timeout;
        while !self.runtime.is_quiescent() && Instant::now() < deadline {
            std::thread::yield_now();
        }
        if !self.runtime.is_quiescent() {
            return Err("owned workload runtime did not become quiescent".to_string());
        }
        first_error.map_or(Ok(outputs), Err)
    }
}

impl AsupersyncWorkerRegion {
    pub fn open() -> Result<Self, String> {
        Self::open_with_admission(default_admission_pool(), REGISTRATION_TIMEOUT, None)
    }

    pub fn open_with_deadline(execution_deadline: Duration) -> Result<Self, String> {
        Self::open_with_admission(
            default_admission_pool(),
            REGISTRATION_TIMEOUT,
            Some(execution_deadline),
        )
    }

    pub fn open_with_admission(
        admission_pool: AsupersyncAdmissionPool,
        admission_timeout: Duration,
        execution_deadline: Option<Duration>,
    ) -> Result<Self, String> {
        let admission_permit = admission_pool.acquire(admission_timeout)?;
        let runtime = RuntimeBuilder::new()
            .worker_threads(1)
            .thread_name_prefix("hsm-asupersync-candidate")
            .build()
            .map_err(|error| format!("build asupersync candidate runtime: {error}"))?;
        let (cx_tx, cx_rx) = mpsc::sync_channel(1);
        let (cancel_tx, cancel_rx) = oneshot::channel();
        let (cleanup_tx, cleanup_rx) = oneshot::channel::<()>();
        let (finalized_tx, finalized_rx) = mpsc::sync_channel(1);

        runtime
            .handle()
            .try_spawn_with_cx(move |cx| async move {
                let _ = cx_tx.send(cx.clone());
                // Park until the external executor confirms it terminated its
                // process group and reaped its direct child. This used to be a
                // `yield_now()` spin loop polling a sync channel, which kept a
                // scheduler slot hot for the entire lifetime of every admitted
                // worker; the cancellation source is now announced by the
                // canceller, so nothing here needs to observe cancel state
                // until the region is ready to finalize.
                let _ = cleanup_rx.await;
                let outcome = if cx.is_cancel_requested() {
                    WorkerRegionOutcome::Cancelled
                } else {
                    WorkerRegionOutcome::Completed
                };
                let _ = finalized_tx.send(outcome);
            })
            .map_err(|error| format!("spawn asupersync owned region: {error}"))?;

        let cx = cx_rx
            .recv_timeout(REGISTRATION_TIMEOUT)
            .map_err(|error| format!("asupersync region registration timed out: {error}"))?;
        let upstream_region_id = format!("{:?}", cx.region_id());
        let cancellation = AsupersyncCancellationHandle {
            cx,
            notify: Arc::new(Mutex::new(Some(cancel_tx))),
        };
        let deadline_triggered = Arc::new(AtomicBool::new(false));
        let (deadline_stop_tx, deadline_thread) = if let Some(deadline) = execution_deadline {
            let (stop_tx, stop_rx) = mpsc::sync_channel(1);
            let deadline_cancel = cancellation.clone();
            let triggered = Arc::clone(&deadline_triggered);
            let thread = std::thread::Builder::new()
                .name("hsm-asupersync-deadline".to_string())
                .spawn(move || match stop_rx.recv_timeout(deadline) {
                    Err(RecvTimeoutError::Timeout) => {
                        triggered.store(true, Ordering::SeqCst);
                        deadline_cancel.request_deadline();
                    }
                    Ok(()) | Err(RecvTimeoutError::Disconnected) => {}
                })
                .map_err(|error| format!("spawn asupersync deadline monitor: {error}"))?;
            (Some(stop_tx), Some(thread))
        } else {
            (None, None)
        };

        Ok(Self {
            runtime,
            region_id: Uuid::new_v4(),
            upstream_region_id,
            cancellation,
            cancel_rx: Some(cancel_rx),
            cleanup_tx: Some(cleanup_tx),
            finalized_rx,
            admission_pool,
            _admission_permit: admission_permit,
            deadline_triggered,
            deadline_stop_tx,
            deadline_thread,
        })
    }

    #[must_use]
    pub fn region_id(&self) -> Uuid {
        self.region_id
    }

    #[must_use]
    pub fn cancellation_handle(&self) -> AsupersyncCancellationHandle {
        self.cancellation.clone()
    }

    pub fn take_cancellation(
        &mut self,
    ) -> Result<oneshot::Receiver<AsupersyncCancellationSource>, String> {
        self.cancel_rx
            .take()
            .ok_or_else(|| "asupersync cancellation receiver already taken".to_string())
    }

    /// Acknowledge that the existing executor has terminated and reaped its
    /// owned process group. The upstream task cannot finalize before this.
    pub fn complete_external_cleanup(&mut self) -> Result<(), String> {
        self.cleanup_tx
            .take()
            .ok_or_else(|| "asupersync external cleanup already completed".to_string())?
            .send(())
            .map_err(|()| "signal asupersync external cleanup: receiver dropped".to_string())
    }

    fn stop_deadline_monitor(&mut self) {
        if let Some(tx) = self.deadline_stop_tx.take() {
            let _ = tx.send(());
        }
        if let Some(thread) = self.deadline_thread.take() {
            let _ = thread.join();
        }
    }

    pub fn drain(mut self, timeout: Duration) -> Result<AsupersyncDrainReport, String> {
        self.stop_deadline_monitor();
        let deadline = Instant::now() + timeout;
        let outcome = self
            .finalized_rx
            .recv_timeout(timeout)
            .map_err(|error| format!("asupersync region drain timed out: {error}"))?;
        while !self.runtime.is_quiescent() && Instant::now() < deadline {
            std::thread::sleep(DRAIN_POLL);
        }
        let runtime_quiescent = self.runtime.is_quiescent();
        if !runtime_quiescent {
            return Err("asupersync runtime did not become quiescent before drain deadline".into());
        }
        Ok(AsupersyncDrainReport {
            region_id: self.region_id,
            upstream_region_id: self.upstream_region_id.clone(),
            outcome,
            external_cleanup_confirmed: true,
            runtime_quiescent: true,
            admission_capacity: self.admission_pool.snapshot().capacity,
            max_concurrent_regions: self.admission_pool.snapshot().max_observed,
            deadline_triggered: self.deadline_triggered.load(Ordering::SeqCst),
        })
    }
}

impl Drop for AsupersyncWorkerRegion {
    fn drop(&mut self) {
        self.stop_deadline_monitor();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owned_task_group_runs_and_drains_real_asupersync_work() {
        let completed = Arc::new(AtomicBool::new(false));
        let mut group = OwnedTaskGroup::<()>::new().expect("create owned group");
        let completed_for_task = Arc::clone(&completed);
        group
            .spawn(move |_cx, cancellation| async move {
                while !cancellation.is_requested() {
                    asupersync::runtime::yield_now().await;
                }
                completed_for_task.store(true, Ordering::Release);
                Ok(())
            })
            .expect("spawn owned task");
        std::thread::sleep(Duration::from_millis(5));
        group.cancellation().request_cancel();
        group
            .join(Duration::from_secs(2))
            .expect("drain owned task");
        assert!(completed.load(Ordering::Acquire));
    }

    #[test]
    fn owned_task_group_propagates_task_errors_without_hiding_them() {
        let mut group = OwnedTaskGroup::<()>::new().expect("create owned group");
        group
            .spawn(|_cx, _cancellation| async { Err("owned workload failed".to_string()) })
            .expect("spawn owned task");
        let error = group
            .join(Duration::from_secs(2))
            .expect_err("error must surface");
        assert_eq!(error, "owned workload failed");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn real_cx_cancellation_waits_for_external_cleanup_before_finalize() {
        let mut region = AsupersyncWorkerRegion::open().expect("open real region");
        let region_id = region.region_id();
        let cancel = region.cancellation_handle();
        let cancelled = region.take_cancellation().expect("take cancellation");

        cancel.request_cancel();
        cancelled.await.expect("Cx cancellation reaches executor");

        let premature = region.finalized_rx.recv_timeout(Duration::from_millis(25));
        assert!(
            premature.is_err(),
            "region finalized before external process cleanup"
        );

        region
            .complete_external_cleanup()
            .expect("acknowledge process cleanup");
        let report = region
            .drain(Duration::from_secs(2))
            .expect("drain owned region");
        assert_eq!(report.region_id, region_id);
        assert_eq!(report.outcome, WorkerRegionOutcome::Cancelled);
        assert!(report.external_cleanup_confirmed);
        assert!(report.runtime_quiescent);
        assert_eq!(report.admission_capacity, DEFAULT_MAX_CONCURRENT_REGIONS);
        assert!(report.max_concurrent_regions >= 1);
        assert!(!report.deadline_triggered);
    }

    #[test]
    fn normal_completion_drains_without_manufacturing_cancellation() {
        let mut region = AsupersyncWorkerRegion::open().expect("open real region");
        region
            .complete_external_cleanup()
            .expect("acknowledge process cleanup");
        let report = region
            .drain(Duration::from_secs(2))
            .expect("drain owned region");
        assert_eq!(report.outcome, WorkerRegionOutcome::Completed);
        assert!(report.runtime_quiescent);
        assert_eq!(report.admission_capacity, DEFAULT_MAX_CONCURRENT_REGIONS);
        assert!(report.max_concurrent_regions >= 1);
        assert!(!report.deadline_triggered);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn deadline_cancels_real_cx_and_still_requires_external_cleanup() {
        let pool = AsupersyncAdmissionPool::new(1);
        let mut region = AsupersyncWorkerRegion::open_with_admission(
            pool,
            Duration::from_secs(1),
            Some(Duration::from_millis(20)),
        )
        .expect("open deadline-bound region");
        let cancelled = region.take_cancellation().expect("take cancellation");

        assert_eq!(
            cancelled.await.expect("deadline reaches executor"),
            AsupersyncCancellationSource::Deadline
        );
        assert!(
            region
                .finalized_rx
                .recv_timeout(Duration::from_millis(25))
                .is_err(),
            "deadline cancellation finalized before external cleanup"
        );

        region
            .complete_external_cleanup()
            .expect("acknowledge process cleanup");
        let report = region
            .drain(Duration::from_secs(2))
            .expect("drain deadline-cancelled region");
        assert_eq!(report.outcome, WorkerRegionOutcome::Cancelled);
        assert!(report.deadline_triggered);
        assert_eq!(report.admission_capacity, 1);
        assert_eq!(report.max_concurrent_regions, 1);
    }

    #[test]
    fn bounded_admission_times_out_and_drop_restores_capacity() {
        let pool = AsupersyncAdmissionPool::new(1);
        let first =
            AsupersyncWorkerRegion::open_with_admission(pool.clone(), Duration::from_secs(1), None)
                .expect("admit first region");
        let saturated = AsupersyncWorkerRegion::open_with_admission(
            pool.clone(),
            Duration::from_millis(20),
            None,
        )
        .err()
        .expect("saturated pool must reject admission");
        assert!(saturated.contains("timed out at capacity 1"));
        assert_eq!(pool.snapshot().in_use, 1);

        drop(first);
        assert_eq!(pool.snapshot().in_use, 0);

        let mut replacement =
            AsupersyncWorkerRegion::open_with_admission(pool.clone(), Duration::from_secs(1), None)
                .expect("RAII permit restores admission");
        replacement
            .complete_external_cleanup()
            .expect("complete replacement");
        let report = replacement
            .drain(Duration::from_secs(2))
            .expect("drain replacement");
        assert_eq!(report.max_concurrent_regions, 1);
        assert_eq!(pool.snapshot().in_use, 0);
    }

    #[test]
    fn real_mpsc_capacity_one_applies_backpressure_and_delivers_exactly_once() {
        let runtime = RuntimeBuilder::new()
            .worker_threads(1)
            .thread_name_prefix("hsm-asupersync-mpsc-proof")
            .build()
            .expect("build runtime");
        let (sender, mut receiver) = asupersync::channel::mpsc::channel(1);
        let (result_tx, result_rx) = mpsc::sync_channel(1);

        runtime
            .handle()
            .try_spawn_with_cx(move |cx| async move {
                sender.send(&cx, 11_u8).await.expect("send first");
                sender
                    .send(&cx, 22_u8)
                    .await
                    .expect("send second after capacity frees");
            })
            .expect("spawn producer");
        runtime
            .handle()
            .try_spawn_with_cx(move |cx| async move {
                asupersync::runtime::yield_now().await;
                let first = receiver.recv(&cx).await.expect("receive first");
                let second = receiver.recv(&cx).await.expect("receive second");
                result_tx.send((first, second)).expect("publish result");
            })
            .expect("spawn consumer");

        assert_eq!(
            result_rx
                .recv_timeout(Duration::from_secs(2))
                .expect("bounded channel completes"),
            (11, 22)
        );
        let deadline = Instant::now() + Duration::from_secs(2);
        while !runtime.is_quiescent() && Instant::now() < deadline {
            std::thread::sleep(DRAIN_POLL);
        }
        assert!(runtime.is_quiescent());
    }

    #[test]
    fn real_lab_runtime_dpor_explores_owned_region_task_interleavings() {
        use asupersync::lab::{DporExplorer, ExplorerConfig};
        use asupersync::types::{Budget, CancelReason};

        let mut explorer = DporExplorer::new(ExplorerConfig::new(0x3c8, 16));
        let report = explorer.explore(|runtime| {
            let region = runtime.state.create_root_region(Budget::INFINITE);
            let (cancellation_task, _) = runtime
                .state
                .create_task(region, Budget::INFINITE, async {
                    asupersync::runtime::yield_now().await;
                })
                .expect("create cancellation-side task");
            let (cleanup_task, _) = runtime
                .state
                .create_task(region, Budget::INFINITE, async {
                    asupersync::runtime::yield_now().await;
                })
                .expect("create cleanup-side task");
            {
                let mut scheduler = runtime.scheduler.lock();
                scheduler.schedule(cancellation_task, 0);
                scheduler.schedule(cleanup_task, 0);
            }
            runtime.run_until_quiescent();
        });

        assert!(!report.has_violations());
        assert!(report.total_runs > 0);
        assert!(report.unique_classes > 0);
        let coverage = explorer.dpor_coverage();
        assert_eq!(coverage.base.total_runs, report.total_runs);
        assert!(coverage.base.equivalence_classes > 0);

        let mut cancellation_explorer = DporExplorer::new(ExplorerConfig::new(0x3c8_03, 16));
        let cancellation_report = cancellation_explorer.explore(|runtime| {
            let root = runtime.state.create_root_region(Budget::INFINITE);
            let child = runtime
                .state
                .create_child_region(root, Budget::INFINITE)
                .expect("create child region");
            let grandchild = runtime
                .state
                .create_child_region(child, Budget::INFINITE)
                .expect("create grandchild region");
            let mut task_ids = Vec::new();
            for region in [root, child, grandchild] {
                let (task, _) = runtime
                    .state
                    .create_task(region, Budget::INFINITE, async {
                        asupersync::runtime::yield_now().await;
                    })
                    .expect("create nested task");
                task_ids.push(task);
            }
            let scheduled = runtime.state.cancel_request(
                root,
                &CancelReason::user("orphan-prevention proof"),
                None,
            );
            assert_eq!(scheduled.len(), task_ids.len());
            {
                let mut scheduler = runtime.scheduler.lock();
                for (task, priority) in scheduled {
                    scheduler.schedule_cancel(task, priority);
                }
            }
            runtime.run_until_quiescent();
            assert_eq!(runtime.state.live_task_count(), 0);
        });
        assert!(!cancellation_report.has_violations());
        assert!(cancellation_report.total_runs > 0);
    }

    #[test]
    fn cancellation_cascade_never_strands_a_cancel_requested_task() {
        use asupersync::lab::LabRuntime;
        use asupersync::types::{Budget, CancelReason};

        const TRIALS: usize = 1_000;
        const PARENTS: usize = 8;
        const GRANDCHILDREN_PER_PARENT: usize = 4;
        const SEED: u64 = 0x3c8_cafe ^ 0x0f0f;

        for trial in 1..=TRIALS {
            let mut runtime = LabRuntime::with_seed(SEED);
            let root = runtime.state.create_root_region(Budget::INFINITE);
            let mut tasks = Vec::with_capacity(PARENTS * (GRANDCHILDREN_PER_PARENT + 1));
            for _ in 0..PARENTS {
                let parent = runtime
                    .state
                    .create_child_region(root, Budget::INFINITE)
                    .expect("create parent region");
                let (parent_task, _) = runtime
                    .state
                    .create_task(parent, Budget::INFINITE, async {
                        asupersync::runtime::yield_now().await;
                    })
                    .expect("create parent task");
                tasks.push(parent_task);
                for _ in 0..GRANDCHILDREN_PER_PARENT {
                    let grandchild = runtime
                        .state
                        .create_child_region(parent, Budget::INFINITE)
                        .expect("create grandchild region");
                    let (task, _) = runtime
                        .state
                        .create_task(grandchild, Budget::INFINITE, async {
                            asupersync::runtime::yield_now().await;
                        })
                        .expect("create grandchild task");
                    tasks.push(task);
                }
            }

            let scheduled = runtime.state.cancel_request(
                root,
                &CancelReason::user("candidate cancellation-cascade regression"),
                None,
            );
            assert_eq!(scheduled.len(), tasks.len(), "trial {trial}");
            {
                let mut scheduler = runtime.scheduler.lock();
                for (task, priority) in scheduled {
                    scheduler.schedule_cancel(task, priority);
                }
            }
            let steps = runtime.run_until_quiescent();
            assert_eq!(
                runtime.state.live_task_count(),
                0,
                "trial {trial} stranded a task after {steps} steps: {:?}",
                runtime
                    .state
                    .tasks_iter()
                    .map(|(_, task)| (&task.id, &task.state))
                    .collect::<Vec<_>>()
            );
            assert!(runtime.is_quiescent(), "trial {trial} was not quiescent");
        }
    }
}
