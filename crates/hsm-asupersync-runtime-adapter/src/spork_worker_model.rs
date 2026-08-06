//! Spork model of Company OS worker supervision — offline verification only.
//!
//! This module models the lifecycle that
//! [`crate::AsupersyncWorkerRegion`] implements against a real runtime, but as
//! a Spork application driven by the deterministic `LabRuntime`. Nothing here
//! runs in production, dispatches work, or touches the ledger: it exists so the
//! supervision *shape* can be checked by upstream's oracle suite under a fixed
//! seed, which is the kind of evidence the `hsm-3c8` promotion gate asks for.
//!
//! ## What is modelled
//!
//! | Production element | Model element |
//! |---|---|
//! | worker region owning an external process group | `AppSpec` root region + supervisor |
//! | executor session that accepts dispatched work | [`WorkerSession`] GenServer |
//! | in-flight dispatch awaiting an outcome | a `call` reply obligation |
//! | `complete_external_cleanup()` before finalize | [`WorkerSession::on_stop`] setting `cleanup_confirmed` |
//! | deadline cancellation (`CancelKind::Timeout`) | `WorkerCast::CancelRequested` |
//! | process-group reap | the `process_reaper` child |
//!
//! ## Why the reply obligation is the interesting part
//!
//! Company OS classifies a cancelled or panicked region as
//! `BoundaryOutcome::Ambiguous`: the outbound effect may or may not have
//! landed, so it must reconcile rather than retry. Spork states the same
//! constraint one level down as reply linearity (SINV-1): a `call` obligation
//! must reach `Committed` or `Aborted`, never silently vanish. `LabConfig`
//! enables `panic_on_obligation_leak` by default, so a dispatch that is
//! stranded by cancellation fails the run instead of disappearing.
//!
//! ## How to run
//!
//! ```bash
//! # oracles + reply linearity (shape determinism only)
//! cargo +nightly-2026-07-28 test -p hsm-asupersync-runtime-adapter \
//!   --features runtime spork_worker_model
//!
//! # adds reproducible schedule_hash / trace_fingerprint assertions
//! cargo +nightly-2026-07-28 test -p hsm-asupersync-runtime-adapter \
//!   --features lab-determinism spork_worker_model
//! ```
//!
//! ## Which trace fields are reproducible
//!
//! Measured on this model (same seed, `steps_total=11`, `event_count=35` in
//! every run), across repeated runs in one process and across fresh processes:
//!
//! | Field | Without `lab-determinism` | With `lab-determinism` |
//! |---|---|---|
//! | `steps_total`, `event_count` | stable | stable |
//! | `trace_certificate.schedule_hash` | random per run | **stable** |
//! | `trace_fingerprint` | random per run | **stable** |
//! | `trace_certificate.event_hash` | random per run | random per run |
//!
//! The cause of the first two rows is `DetHasher::default()`: upstream picks
//! the fixed lab seed only under `asupersync/test-internals`, and otherwise
//! `for_production()`, which seeds from `RandomState` plus a stack address and
//! thread id. Any replay artifact recorded without that feature therefore has
//! a per-process-random fingerprint and cannot be compared to anything.
//!
//! `event_hash` stayed non-reproducible in both configurations; the source was
//! not isolated. Pin `trace_fingerprint` or `schedule_hash` as replay evidence,
//! never `event_hash`.
//!
//! ## Schedule coverage needs chaos, not just seeds
//!
//! Varying the `LabConfig` seed alone does **not** vary this model's schedule:
//! 32 seeds produced exactly **1** distinct `trace_fingerprint`. The model is
//! small enough that no scheduling tie-break ever depends on the seed, so a
//! plain seed sweep re-runs one interleaving N times and any coverage claim
//! from it is decorative.
//!
//! `LabConfig::with_light_chaos()` is what actually perturbs the schedule —
//! it injects delays and cancellation at poll points. The same 32 seeds then
//! reach **7** distinct schedule classes. Anything asserting "holds across
//! schedules" should enable chaos and report the class count, or it is not
//! measuring what it claims.
//!
//! Chaos also produces legitimate runs where the app shuts down before the
//! client dispatches anything. Those runs satisfy `replied == dispatched`
//! trivially, so vacuity is guarded in aggregate (a minimum fraction of runs
//! must have dispatched something) rather than per run.
//!
//! ## Why not `DporExplorer`
//!
//! `DporExplorer`'s run oracle counts any still-live task at end of run as a
//! `TaskLeak`, and a GenServer is non-terminating by design — it stops on
//! cancellation or mailbox disconnect, which is what the app lifecycle
//! provides. Driving an `AppSpec` inside `explore()` therefore reports
//! `TaskLeak { count: 1 }` at the step limit on every seed, with an identical
//! fingerprint (verified across 24 seeds). Upstream's own multi-seed Spork
//! conformance tests use a per-seed `SporkAppHarness` and compare
//! fingerprints, which is what the sweep here does. True DPOR over supervision
//! would need a spork-aware explorer entry point that 0.3.9 does not expose.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use asupersync::app::AppSpec;
use asupersync::cx::{Cx, Scope};
use asupersync::gen_server::{GenServer, GenServerRef, Reply, SystemMsg};
use asupersync::runtime::state::RuntimeState;
use asupersync::runtime::SpawnError;
use asupersync::supervision::{ChildSpec, RestartConfig, SupervisionStrategy};
use asupersync::types::policy::FailFast;
use asupersync::types::{Budget, Outcome, TaskId};

/// Mailbox capacity for the modelled session. Bounded on purpose: the
/// production admission pool is bounded too, and `CastOverflowPolicy::Reject`
/// is what turns saturation into explicit backpressure instead of unbounded
/// queue growth.
const SESSION_MAILBOX_CAPACITY: usize = 8;

/// A unit of dispatched work. Mirrors the shape of a worker dispatch: the
/// caller is owed exactly one outcome per unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerCall {
    /// Dispatch one unit of work and wait for its receipt.
    Dispatch { unit: u32 },
}

/// Fire-and-forget signals into the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerCast {
    /// Parent/operator cancellation, or a deadline firing. Both arrive the same
    /// way here because both produce an `Ambiguous` boundary outcome upstream.
    CancelRequested,
}

/// What a caller receives for a dispatched unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkReceipt {
    pub unit: u32,
    /// `false` once cancellation has been observed: the session refuses new
    /// work after cancel, exactly as `AsupersyncRegion::record_step` does.
    pub accepted: bool,
}

/// Observable counters, shared with the test so a run can prove it did work
/// rather than passing vacuously.
#[derive(Debug, Default)]
pub struct SessionObservations {
    pub dispatched: AtomicU32,
    pub replied: AtomicU32,
    pub casts_seen: AtomicU32,
    pub cancel_seen: AtomicBool,
    pub cleanup_confirmed: AtomicBool,
    pub started: AtomicBool,
}

impl SessionObservations {
    #[must_use]
    pub fn dispatched(&self) -> u32 {
        self.dispatched.load(Ordering::SeqCst)
    }

    #[must_use]
    pub fn replied(&self) -> u32 {
        self.replied.load(Ordering::SeqCst)
    }

    #[must_use]
    pub fn cleanup_confirmed(&self) -> bool {
        self.cleanup_confirmed.load(Ordering::SeqCst)
    }

    #[must_use]
    pub fn started(&self) -> bool {
        self.started.load(Ordering::SeqCst)
    }
}

/// The modelled executor session.
pub struct WorkerSession {
    obs: Arc<SessionObservations>,
}

impl WorkerSession {
    #[must_use]
    pub fn new(obs: Arc<SessionObservations>) -> Self {
        Self { obs }
    }
}

impl GenServer for WorkerSession {
    type Call = WorkerCall;
    type Reply = WorkReceipt;
    type Cast = WorkerCast;
    type Info = SystemMsg;

    fn handle_call(
        &mut self,
        _cx: &Cx,
        request: Self::Call,
        reply: Reply<Self::Reply>,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async move {
            let WorkerCall::Dispatch { unit } = request;
            self.obs.dispatched.fetch_add(1, Ordering::SeqCst);
            let accepted = !self.obs.cancel_seen.load(Ordering::SeqCst);
            // SINV-1: this handle MUST be consumed. Dropping it is an
            // obligation leak, which is precisely the failure mode Company OS
            // calls a stranded dispatch.
            let _outcome = reply.send(WorkReceipt { unit, accepted });
            self.obs.replied.fetch_add(1, Ordering::SeqCst);
        })
    }

    fn handle_cast(
        &mut self,
        _cx: &Cx,
        msg: Self::Cast,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async move {
            self.obs.casts_seen.fetch_add(1, Ordering::SeqCst);
            match msg {
                WorkerCast::CancelRequested => {
                    self.obs.cancel_seen.store(true, Ordering::SeqCst);
                }
            }
        })
    }

    fn on_start(&mut self, _cx: &Cx) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async move {
            self.obs.started.store(true, Ordering::SeqCst);
        })
    }

    fn on_stop(&mut self, _cx: &Cx) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async move {
            // Models `complete_external_cleanup()`: the region must not be
            // considered finalized until the external process group has been
            // reaped. In production this is a channel ack from the executor;
            // here it is the drain phase running under the stop budget.
            self.obs.cleanup_confirmed.store(true, Ordering::SeqCst);
        })
    }

    fn on_stop_budget(&self) -> Budget {
        // Bounded cleanup, matching the production drain deadline.
        Budget::MINIMAL
    }
}

/// Everything a test needs to inspect one modelled run.
pub struct WorkerAppModel {
    pub app: AppSpec,
    pub observations: Arc<SessionObservations>,
    /// Populated when the session child starts; lets the dispatch client find
    /// the server without a name registry.
    pub session_ref: Arc<Mutex<Option<GenServerRef<WorkerSession>>>>,
    /// Task ids created by the model, in start order, for explicit scheduling.
    pub task_ids: Arc<Mutex<Vec<TaskId>>>,
    /// `Some(true)` when the dispatch client's call returned a receipt,
    /// `Some(false)` when it returned a `CallError`, `None` when the client
    /// never got to run.
    pub dispatch_ok: Arc<Mutex<Option<bool>>>,
    /// Set when the reaper child ran, modelling the process-group reap.
    pub reaped: Arc<AtomicBool>,
}

/// Builds the modelled worker-supervision app.
///
/// `dispatch_units` is how many units the client child dispatches before
/// finishing; `cancel_after` optionally injects a cancel cast after that many
/// dispatches, so a run can exercise the cancel-mid-flight interleaving.
#[must_use]
pub fn worker_app(dispatch_units: u32, cancel_after: Option<u32>) -> WorkerAppModel {
    let observations = Arc::new(SessionObservations::default());
    let session_ref: Arc<Mutex<Option<GenServerRef<WorkerSession>>>> = Arc::new(Mutex::new(None));
    let task_ids: Arc<Mutex<Vec<TaskId>>> = Arc::new(Mutex::new(Vec::new()));
    let dispatch_ok: Arc<Mutex<Option<bool>>> = Arc::new(Mutex::new(None));
    let reaped = Arc::new(AtomicBool::new(false));

    let session_child = {
        let obs = Arc::clone(&observations);
        let slot = Arc::clone(&session_ref);
        let ids = Arc::clone(&task_ids);
        ChildSpec::new(
            "executor_session",
            move |scope: &Scope<'static, FailFast>,
                  state: &mut RuntimeState,
                  cx: &Cx|
                  -> Result<TaskId, SpawnError> {
                let server = WorkerSession::new(Arc::clone(&obs));
                let (handle, stored) =
                    scope.spawn_gen_server(state, cx, server, SESSION_MAILBOX_CAPACITY)?;
                let task_id = handle.task_id();
                state.store_spawned_task(task_id, stored);
                *slot.lock().expect("session slot poisoned") = Some(handle.server_ref());
                ids.lock().expect("task id slot poisoned").push(task_id);
                Ok(task_id)
            },
        )
        // A session that panicked or was cancelled must never be restarted —
        // SINV-2, and the same rule as `RegionOutcome::is_ambiguous`.
        .with_restart(SupervisionStrategy::Stop)
    };

    let reaper_child = {
        let flag = Arc::clone(&reaped);
        let ids = Arc::clone(&task_ids);
        ChildSpec::new(
            "process_reaper",
            move |scope: &Scope<'static, FailFast>,
                  state: &mut RuntimeState,
                  _cx: &Cx|
                  -> Result<TaskId, SpawnError> {
                let flag = Arc::clone(&flag);
                let (task_id, _handle) = state.create_task(
                    scope.region_id(),
                    scope.budget(),
                    async move {
                        asupersync::runtime::yield_now().await;
                        flag.store(true, Ordering::SeqCst);
                    },
                )?;
                ids.lock().expect("task id slot poisoned").push(task_id);
                Ok(task_id)
            },
        )
        .with_restart(SupervisionStrategy::Stop)
    };

    let client_child = {
        let slot = Arc::clone(&session_ref);
        let result = Arc::clone(&dispatch_ok);
        let ids = Arc::clone(&task_ids);
        ChildSpec::new(
            "dispatch_client",
            move |scope: &Scope<'static, FailFast>,
                  state: &mut RuntimeState,
                  cx: &Cx|
                  -> Result<TaskId, SpawnError> {
                let server_ref = slot
                    .lock()
                    .expect("session slot poisoned")
                    .clone()
                    .expect("dependency order must start executor_session first");
                let result = Arc::clone(&result);
                let call_cx = cx.clone();
                let (task_id, _handle) = state.create_task(
                    scope.region_id(),
                    scope.budget(),
                    async move {
                        let mut all_ok = true;
                        for unit in 0..dispatch_units {
                            if cancel_after == Some(unit) {
                                let _ = server_ref
                                    .cast(&call_cx, WorkerCast::CancelRequested)
                                    .await;
                            }
                            match server_ref
                                .call(&call_cx, WorkerCall::Dispatch { unit })
                                .await
                            {
                                Ok(_receipt) => {}
                                Err(_err) => all_ok = false,
                            }
                        }
                        *result.lock().expect("dispatch slot poisoned") = Some(all_ok);
                    },
                )?;
                ids.lock().expect("task id slot poisoned").push(task_id);
                Ok(task_id)
            },
        )
        // The client depends on the session: dependencies start first, and the
        // restart plan cancels dependents-first.
        .depends_on("executor_session")
        .with_restart(SupervisionStrategy::Stop)
    };

    let app = AppSpec::new("hsm_worker_supervision")
        .with_budget(Budget::INFINITE)
        .child(session_child)
        .child(reaper_child)
        .child(client_child);

    WorkerAppModel {
        app,
        observations,
        session_ref,
        task_ids,
        dispatch_ok,
        reaped,
    }
}

/// Mirrors `RegionOutcome::is_ambiguous` from
/// `src/company_os/region_runtime.rs`: `Cancelled` and `Panicked` leave an
/// outbound effect's fate UNKNOWN, so they must reconcile, never retry.
///
/// Restated here rather than imported because the root crate depends on this
/// adapter by path — the dependency cannot run the other way.
#[must_use]
pub fn leaves_effect_fate_unknown(outcome: &Outcome<(), ()>) -> bool {
    matches!(outcome, Outcome::Cancelled(_) | Outcome::Panicked(_))
}

/// An app whose single child panics on its first poll, under an *explicit*
/// restart policy. Used to check that a panic is not restarted even when the
/// child asked to be.
///
/// Returns the spec, a counter incremented once per child start, and the task
/// ids the child created (which the caller must schedule, exactly as
/// [`worker_app`]'s children must be).
#[must_use]
pub fn panicking_child_app() -> (AppSpec, Arc<AtomicU32>, Arc<Mutex<Vec<TaskId>>>) {
    let starts = Arc::new(AtomicU32::new(0));
    let task_ids: Arc<Mutex<Vec<TaskId>>> = Arc::new(Mutex::new(Vec::new()));
    let child = {
        let starts = Arc::clone(&starts);
        let ids = Arc::clone(&task_ids);
        ChildSpec::new(
            "panicking_worker",
            move |scope: &Scope<'static, FailFast>,
                  state: &mut RuntimeState,
                  _cx: &Cx|
                  -> Result<TaskId, SpawnError> {
                let starts = Arc::clone(&starts);
                let (task_id, _handle) = state.create_task(
                    scope.region_id(),
                    scope.budget(),
                    async move {
                        starts.fetch_add(1, Ordering::SeqCst);
                        panic!("modelled worker crash");
                    },
                )?;
                ids.lock().expect("task id slot poisoned").push(task_id);
                Ok(task_id)
            },
        )
        .with_restart(SupervisionStrategy::Restart(RestartConfig::new(
            10,
            std::time::Duration::from_secs(60),
        )))
    };

    let app = AppSpec::new("hsm_panicking_worker")
        .with_budget(Budget::INFINITE)
        .child(child);
    (app, starts, task_ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use asupersync::lab::SporkAppHarness;
    use asupersync::supervision::{StopReason, SupervisionDecision, Supervisor};
    use asupersync::types::{CancelReason, PanicPayload, RegionId};
    use std::time::Duration;

    /// Drives the model and returns the harness report, scheduling every task
    /// the model created so a green result cannot come from nothing running.
    fn run_model(seed: u64, model: WorkerAppModel) -> asupersync::lab::runtime::SporkHarnessReport {
        let WorkerAppModel {
            app,
            task_ids,
            observations,
            ..
        } = model;
        let harness = SporkAppHarness::with_seed(seed, app).expect("app must start");

        {
            let ids = task_ids.lock().expect("task id slot poisoned");
            assert!(
                !ids.is_empty(),
                "no child tasks were created; the model would pass vacuously"
            );
            let mut scheduler = harness.runtime().scheduler.lock();
            for task_id in ids.iter() {
                scheduler.schedule(*task_id, 0);
            }
        }

        let report = harness.run_to_report().expect("app must stop cleanly");
        assert!(
            observations.started(),
            "seed {seed}: session on_start never ran"
        );
        report
    }

    /// Same as [`run_model`] but with an explicit [`LabConfig`], so a caller
    /// can enable chaos. Returns the error instead of panicking: under chaos
    /// the app lifecycle itself may fail, and that is data, not a test bug.
    fn try_run_model(
        config: asupersync::lab::LabConfig,
        model: WorkerAppModel,
    ) -> Result<asupersync::lab::runtime::SporkHarnessReport, String> {
        let WorkerAppModel { app, task_ids, .. } = model;
        let harness = SporkAppHarness::new(config, app).map_err(|e| format!("start: {e}"))?;
        {
            let ids = task_ids.lock().expect("task id slot poisoned");
            assert!(!ids.is_empty(), "no child tasks were created");
            let mut scheduler = harness.runtime().scheduler.lock();
            for task_id in ids.iter() {
                scheduler.schedule(*task_id, 0);
            }
        }
        harness.run_to_report().map_err(|e| format!("stop: {e}"))
    }

    #[test]
    fn worker_supervision_model_passes_all_oracles() {
        let model = worker_app(3, None);
        let observations = Arc::clone(&model.observations);
        let dispatch_ok = Arc::clone(&model.dispatch_ok);
        let reaped = Arc::clone(&model.reaped);

        let report = run_model(0x3c8_5f00, model);

        assert!(
            report.run.oracle_report.all_passed(),
            "oracle failures: {:?}",
            report.run.oracle_report.failures()
        );
        assert!(
            report.run.invariant_violations.is_empty(),
            "invariant violations: {:?}",
            report.run.invariant_violations
        );
        assert!(report.run.quiescent, "app did not reach quiescence");

        assert_eq!(observations.dispatched(), 3, "all units must be dispatched");
        assert_eq!(
            observations.replied(),
            observations.dispatched(),
            "every dispatch must produce exactly one reply (SINV-1)"
        );
        assert_eq!(
            *dispatch_ok.lock().expect("dispatch slot poisoned"),
            Some(true),
            "client must observe a receipt for every dispatch"
        );
        assert!(reaped.load(Ordering::SeqCst), "reaper child never ran");
        assert!(
            observations.cleanup_confirmed(),
            "on_stop must confirm cleanup before the region finalizes"
        );
    }

    #[test]
    fn cancel_mid_flight_never_strands_a_reply_obligation() {
        // Cancel after the first unit: the remaining dispatches race the cancel.
        let model = worker_app(4, Some(1));
        let observations = Arc::clone(&model.observations);

        let report = run_model(0x3c8_ca9ce1, model);

        assert!(
            report.run.oracle_report.all_passed(),
            "oracle failures under mid-flight cancel: {:?}",
            report.run.oracle_report.failures()
        );
        assert!(
            report.run.invariant_violations.is_empty(),
            "invariant violations under mid-flight cancel: {:?}",
            report.run.invariant_violations
        );
        // The load-bearing assertion: reply count tracks dispatch count even
        // though cancellation interleaved. A stranded dispatch would show up
        // as replied < dispatched, or as an obligation-leak panic.
        assert_eq!(
            observations.replied(),
            observations.dispatched(),
            "cancellation stranded a dispatch without resolving its obligation"
        );
        assert!(observations.cleanup_confirmed());
    }

    #[test]
    fn model_is_deterministic_across_repeated_runs_of_one_seed() {
        const SEED: u64 = 0x3c8_de7;
        let runs: Vec<_> = (0..3)
            .map(|_| run_model(SEED, worker_app(3, Some(1))))
            .collect();

        for (i, r) in runs.iter().enumerate() {
            println!(
                "run {i}: steps_total={} trace_len={} event_count={} event_hash={} schedule_hash={} fingerprint={}",
                r.run.steps_total,
                r.run.trace_len,
                r.run.trace_certificate.event_count,
                r.run.trace_certificate.event_hash,
                r.run.trace_certificate.schedule_hash,
                r.run.trace_fingerprint,
            );
        }

        for w in runs.windows(2) {
            // Shape determinism holds in any build: same seed, same number of
            // scheduler steps and the same number of trace events.
            assert_eq!(
                w[0].run.steps_total, w[1].run.steps_total,
                "same seed executed a different number of steps"
            );
            assert_eq!(
                w[0].run.trace_certificate.event_count,
                w[1].run.trace_certificate.event_count,
                "same seed produced a different number of trace events"
            );

            // Hash determinism requires upstream's fixed lab hash seed. Without
            // `asupersync/test-internals`, `DetHasher::default()` falls back to
            // `for_production()`, which seeds from `RandomState` plus a stack
            // address and thread id — so these hashes are random per process
            // and comparing them proves nothing. See the `lab-determinism`
            // feature note in Cargo.toml.
            #[cfg(feature = "lab-determinism")]
            {
                assert_eq!(
                    w[0].run.trace_certificate.schedule_hash,
                    w[1].run.trace_certificate.schedule_hash,
                    "same seed produced a different schedule"
                );
                assert_eq!(
                    w[0].run.trace_fingerprint, w[1].run.trace_fingerprint,
                    "same seed produced a different trace equivalence class"
                );
            }
        }
    }

    /// Sweep many seeds through the full app lifecycle and require reply
    /// linearity in *every* resulting schedule.
    ///
    /// The seeded tests above each check one schedule. This one measures how
    /// many distinct schedule classes the sweep actually reached and asserts
    /// the invariant on all of them, so "cancellation never strands a
    /// dispatch" becomes a claim about a set of schedules rather than one.
    ///
    /// Why not `DporExplorer`: its run oracle treats any still-live task at
    /// the end of a run as a `TaskLeak`, and a GenServer is non-terminating by
    /// design — it stops on cancellation or mailbox disconnect, which is what
    /// the app lifecycle provides. Driving an `AppSpec` inside `explore()`
    /// therefore reports `TaskLeak { count: 1 }` at the step limit on every
    /// seed, with an identical fingerprint (verified on 24 seeds). Upstream's
    /// own multi-seed Spork conformance tests use a per-seed `SporkAppHarness`
    /// and compare fingerprints, which is what this does. True DPOR over
    /// supervision needs a spork-aware explorer entry point that upstream
    /// 0.3.9 does not expose.
    ///
    /// Requires `lab-determinism`: without upstream's fixed lab hash seed the
    /// fingerprints are random per run, so counting distinct schedule classes
    /// would be meaningless.
    #[cfg(feature = "lab-determinism")]
    #[test]
    fn seed_sweep_holds_reply_linearity_across_schedule_classes() {
        use std::collections::BTreeSet;

        const SEEDS: u64 = 32;

        let mut classes = BTreeSet::new();
        let mut executions = 0_u32;
        let mut lifecycle_errors: Vec<String> = Vec::new();
        let mut informative = 0_u32;
        let mut total_dispatched = 0_u32;

        for i in 0..SEEDS {
            let seed = 0x3c8_5907_u64.wrapping_add(i.wrapping_mul(0x9e37_79b9));
            let model = worker_app(2, Some(1));
            let observations = Arc::clone(&model.observations);
            let config = asupersync::lab::LabConfig::new(seed).with_light_chaos();
            let report = match try_run_model(config, model) {
                Ok(report) => report,
                Err(error) => {
                    lifecycle_errors.push(format!("seed {seed}: {error}"));
                    continue;
                }
            };

            assert!(
                report.run.oracle_report.all_passed(),
                "seed {seed}: oracle failures {:?}",
                report.run.oracle_report.failures()
            );
            assert!(
                report.run.invariant_violations.is_empty(),
                "seed {seed}: invariant violations {:?}",
                report.run.invariant_violations
            );
            // Under chaos a run may be shut down before the client dispatches
            // anything. That run is legitimate but uninformative, so vacuity is
            // guarded in aggregate below rather than per run.
            if observations.dispatched() > 0 {
                informative += 1;
            }
            total_dispatched += observations.dispatched();
            assert_eq!(
                observations.replied(),
                observations.dispatched(),
                "seed {seed}: stranded a reply obligation"
            );

            classes.insert(report.run.trace_fingerprint);
            executions += 1;
        }

        println!(
            "seed sweep: {executions}/{SEEDS} executions, {} distinct schedule classes, \
             {informative} informative ({total_dispatched} dispatches), \
             {} lifecycle errors {:?}",
            classes.len(),
            lifecycle_errors.len(),
            lifecycle_errors
        );
        assert!(
            executions * 2 >= SEEDS as u32,
            "fewer than half the seeds produced a run: {lifecycle_errors:?}"
        );
        assert!(
            !classes.is_empty(),
            "no schedule classes recorded; the sweep measured nothing"
        );
        assert!(
            informative * 2 >= executions,
            "only {informative}/{executions} runs dispatched anything; \
             the sweep is mostly vacuous"
        );
    }

    /// The gate-relevant invariant, stated as a cross product rather than a
    /// single case: for every supervision strategy and every terminal outcome,
    /// an outcome whose effect fate is unknown must never yield `Restart`.
    ///
    /// This is Spork's SINV-2 and Company OS's `is_ambiguous` rule proved to be
    /// the same rule. The `Err` rows keep it non-vacuous: under `Restart`, an
    /// observed error *does* restart, so the assertion is not passing merely
    /// because nothing ever restarts.
    #[test]
    fn restart_decisions_are_severity_monotone_across_the_cross_product() {
        let outcomes: Vec<(&str, Outcome<(), ()>)> = vec![
            ("Ok", Outcome::Ok(())),
            ("Err", Outcome::Err(())),
            (
                "Cancelled",
                Outcome::Cancelled(CancelReason::user("modelled operator cancel")),
            ),
            (
                "Panicked",
                Outcome::Panicked(PanicPayload::new("modelled worker crash")),
            ),
        ];
        let strategies: Vec<(&str, SupervisionStrategy)> = vec![
            ("Stop", SupervisionStrategy::Stop),
            (
                "Restart",
                SupervisionStrategy::Restart(RestartConfig::new(10, Duration::from_secs(60))),
            ),
            ("Escalate", SupervisionStrategy::Escalate),
        ];

        // `new_for_test` / `new_ephemeral` are gated on `test-internals`;
        // `testing_default` is the only id constructor a plain `runtime` build
        // can reach. Passing `None` for the parent means `Escalate` degrades to
        // a stop — harmless here, since the assertions below only concern
        // Restart decisions.
        let task = TaskId::testing_default();
        let region = RegionId::testing_default();
        let mut restarts_observed = 0_u32;

        for (outcome_name, outcome) in &outcomes {
            for (strategy_name, strategy) in &strategies {
                let mut supervisor = Supervisor::new(strategy.clone());
                let decision = supervisor.on_failure(task, region, None, outcome, 0);

                if leaves_effect_fate_unknown(outcome) {
                    // The load-bearing assertion.
                    assert!(
                        !matches!(decision, SupervisionDecision::Restart { .. }),
                        "{outcome_name} + {strategy_name} produced a Restart, but its \
                         effect fate is unknown and it must reconcile instead"
                    );
                    // And the stop reason must name the real cause, not a
                    // generic explicit stop — that distinction is what lets a
                    // caller map it onto BoundaryOutcome::Ambiguous.
                    let names_cause = matches!(
                        decision,
                        SupervisionDecision::Stop {
                            reason: StopReason::Cancelled(_) | StopReason::Panicked,
                            ..
                        }
                    );
                    assert!(
                        names_cause,
                        "{outcome_name} + {strategy_name} stopped without naming \
                         the cause: {decision:?}"
                    );
                }

                if matches!(outcome, Outcome::Err(())) && strategy_name == &"Restart" {
                    assert!(
                        matches!(decision, SupervisionDecision::Restart { attempt: 1, .. }),
                        "Err + Restart must restart, else this test is vacuous: {decision:?}"
                    );
                    restarts_observed += 1;
                }
            }
        }

        assert_eq!(
            restarts_observed, 1,
            "the non-vacuity case never ran; the cross product is wrong"
        );
    }

    /// End-to-end companion to the cross-product test: a child that actually
    /// panics, under an explicit `Restart` policy, inside a real Spork app.
    #[test]
    fn a_panicking_child_is_not_restarted_in_the_app_path() {
        let (app, starts, task_ids) = panicking_child_app();
        let mut harness = SporkAppHarness::with_seed(0x3c8_0bad, app).expect("app must start");
        {
            let ids = task_ids.lock().expect("task id slot poisoned");
            assert!(!ids.is_empty(), "the panicking child was never created");
            let mut scheduler = harness.runtime().scheduler.lock();
            for task_id in ids.iter() {
                scheduler.schedule(*task_id, 0);
            }
        }
        harness.run_until_quiescent();
        let report = harness.snapshot_report();

        // Non-vacuity first: the child must actually have run and panicked,
        // otherwise "was not restarted" proves nothing.
        assert!(
            starts.load(Ordering::SeqCst) >= 1,
            "the panicking child never ran; the restart assertion would be vacuous"
        );
        assert_eq!(
            starts.load(Ordering::SeqCst),
            1,
            "a panicked child was restarted despite the monotone-severity rule"
        );
        assert!(
            report.run.invariant_violations.is_empty(),
            "invariant violations after a child panic: {:?}",
            report.run.invariant_violations
        );
    }

    #[test]
    fn oracles_hold_across_a_spread_of_seeds() {
        for seed in [1_u64, 7, 42, 0x3c8, 0xdead_beef, 0x5eed_5eed] {
            let model = worker_app(3, Some(1));
            let observations = Arc::clone(&model.observations);
            let report = run_model(seed, model);
            assert!(
                report.run.oracle_report.all_passed(),
                "seed {seed}: oracle failures {:?}",
                report.run.oracle_report.failures()
            );
            assert!(
                report.run.invariant_violations.is_empty(),
                "seed {seed}: invariant violations {:?}",
                report.run.invariant_violations
            );
            assert_eq!(
                observations.replied(),
                observations.dispatched(),
                "seed {seed}: dispatch/reply linearity broken"
            );
        }
    }
}
