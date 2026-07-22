//! `RegionRuntime`: the swappable owned-region runtime seam (bead `hsm-3c8`,
//! Phase 1).
//!
//! Same pattern that worked for the nanocodex adoption: abstract behind a
//! trait in STABLE code, port the shape, keep governance native. Two
//! implementations are anticipated:
//!
//! 1. [`InMemoryRegionRuntime`] — the incumbent tokio/in-memory owned-region
//!    runtime, today's default, on the stable toolchain.
//! 2. An asupersync-backed runtime living behind the existing optional
//!    `asupersync-runtime` feature (nightly; `asupersync` 0.3.x needs unstable
//!    Rust and must not raise the Company OS build floor). It is NOT
//!    implemented here — this seam is what makes it droppable in later
//!    without touching callers.
//!
//! ## Why the outcome type is four-valued
//!
//! A structured-concurrency runtime distinguishes four terminal states, and
//! that lattice maps onto the transport's `BoundaryOutcome` — which is exactly
//! the classification the provider transport currently has to *infer*:
//!
//! | Region outcome | Transport meaning | Why |
//! |---|---|---|
//! | `Completed`  | (not a failure)               | the step finished |
//! | `Failed`     | `ProviderRejected`            | a known, observed terminal failure |
//! | `Cancelled`  | `Ambiguous`                   | cancellation can land *after* a side effect crossed the boundary |
//! | `Panicked`   | `Ambiguous`                   | the step died mid-flight; nothing proves whether the effect landed |
//!
//! `Cancelled` and `Panicked` collapsing to `Ambiguous` is the load-bearing
//! part: both mean "we do not know whether the outbound effect happened", so
//! they must fail closed into reconciliation rather than be retried blindly.
//! See `hsm_agent_transport::BoundaryOutcome` and the `ReconcileOnly` gate.
//!
//! ## Gate items (bead `hsm-3c8` acceptance)
//!
//! The trait surfaces the four things the promotion gate demands evidence
//! for — cancellation propagation, drain, durable region identity, and
//! deterministic replay — as methods rather than prose, so any candidate
//! runtime is answerable against the same questions.
//!
//! Durable region identity deliberately does NOT trust a runtime's own
//! persistence: [`RegionRuntime::durable_identity`] returns the
//! `(region_id, event_seq)` pair that the caller journals into the existing
//! journal-before-dispatch tables (gate item 2).

use hsm_agent_transport::BoundaryOutcome;
use serde_json::{json, Value};
use uuid::Uuid;

use super::asupersync_region::AsupersyncRegion;

/// Terminal state of a supervised region step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegionOutcome {
    Completed,
    /// Observed terminal failure: the step ran and definitively failed.
    Failed,
    /// Cancelled by a parent/operator. May have raced a side effect.
    Cancelled,
    /// Died mid-flight. Nothing proves whether an effect landed.
    Panicked,
}

impl RegionOutcome {
    /// Whether this outcome leaves an outbound side effect's fate UNKNOWN.
    /// Unknown-fate outcomes must fail closed to reconciliation, never retry.
    #[must_use]
    pub const fn is_ambiguous(self) -> bool {
        matches!(self, Self::Cancelled | Self::Panicked)
    }

    /// Stable wire name, used in receipts and evidence.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Panicked => "panicked",
        }
    }
}

/// Maps a region's terminal state onto the transport's boundary
/// classification — the concrete form of the lattice described above.
///
/// `Completed` has no boundary meaning (nothing failed), hence `None`.
/// `Cancelled` and `Panicked` both become
/// [`BoundaryOutcome::Ambiguous`], which a `ReconcileOnly` transport
/// surfaces as `AgentError::ReconciliationRequired` instead of retrying.
/// This is what lets a structured runtime *tell* the transport what it
/// currently has to infer.
#[must_use]
pub fn boundary_outcome_for(outcome: RegionOutcome) -> Option<BoundaryOutcome> {
    match outcome {
        RegionOutcome::Completed => None,
        // A region-level failure is observed and terminal, but the runtime
        // cannot know whether the provider deemed it permanent; treat it as
        // transient so the retry policy — not this mapping — decides.
        RegionOutcome::Failed => Some(BoundaryOutcome::ProviderRejected { permanent: false }),
        RegionOutcome::Cancelled | RegionOutcome::Panicked => Some(BoundaryOutcome::Ambiguous),
    }
}

/// Maps asupersync's real `Outcome<T, E>` onto our [`RegionOutcome`].
///
/// This is the load-bearing correspondence for bead `hsm-3c8`: upstream's
/// four-valued `Outcome` — `Ok / Err / Cancelled(CancelReason) /
/// Panicked(PanicPayload)` — is EXACTLY the lattice `RegionOutcome` defines,
/// so a candidate asupersync-backed runtime can report region outcomes with
/// no lossy re-encoding, and `Cancelled`/`Panicked` flow straight through to
/// [`BoundaryOutcome::Ambiguous`] via [`boundary_outcome_for`].
///
/// Nightly-only: `asupersync` 0.3.x requires unstable Rust and is compiled
/// only under the `asupersync-runtime` feature (it must not raise the Company
/// OS build floor).
#[cfg(feature = "asupersync-runtime")]
#[must_use]
pub fn region_outcome_from_asupersync<T, E>(
    outcome: &asupersync::types::Outcome<T, E>,
) -> RegionOutcome {
    use asupersync::types::Outcome;
    match outcome {
        Outcome::Ok(_) => RegionOutcome::Completed,
        Outcome::Err(_) => RegionOutcome::Failed,
        Outcome::Cancelled(_) => RegionOutcome::Cancelled,
        Outcome::Panicked(_) => RegionOutcome::Panicked,
    }
}

/// Durable region identity journaled by the CALLER (gate item 2): we record
/// this into Company OS tables rather than trusting a runtime's own store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DurableRegionIdentity {
    pub region_id: Uuid,
    /// Monotonic count of recorded events; the replay cursor.
    pub event_seq: u64,
}

/// What a candidate runtime claims to support, answered per-runtime so the
/// promotion gate compares like with like instead of reading prose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegionGateSupport {
    /// Gate 1: cancellation propagates down the region tree.
    pub cancellation_propagation: bool,
    /// Gate 2: durable region identity survives process loss.
    pub durable_identity: bool,
    /// Gate 3: cancellation drain — in-flight work is awaited, not orphaned.
    pub cancellation_drain: bool,
    /// Gate 4: deterministic replay of a recorded schedule.
    pub deterministic_replay: bool,
}

/// A swappable owned-region runtime.
///
/// Intentionally NOT async: the incumbent's region bookkeeping is synchronous,
/// and keeping the seam sync means a candidate runtime cannot smuggle its own
/// executor into callers. Actual task spawning stays with the caller.
pub trait RegionRuntime {
    /// Human-readable runtime name recorded in evidence.
    fn runtime_name(&self) -> &'static str;

    /// Opens a region and returns its durable identity.
    fn open(&mut self, label: &str) -> DurableRegionIdentity;

    /// Records a completed step. Fails when the region is cancelled — a
    /// cancelled region must refuse new work rather than silently accept it.
    ///
    /// # Errors
    ///
    /// Returns an error if the region is cancelled or not open.
    fn record_step(&mut self, label: &str, payload: Value)
        -> Result<DurableRegionIdentity, String>;

    /// Cancels the region. Idempotent.
    fn cancel(&mut self);

    /// Terminal outcome, if the region has reached one.
    fn outcome(&self) -> Option<RegionOutcome>;

    /// Deterministic replay of the recorded event sequence.
    fn replay(&self) -> Value;

    /// What this runtime supports, for the promotion gate.
    fn gate_support(&self) -> RegionGateSupport;

    /// Identity to journal (gate item 2).
    fn durable_identity(&self) -> DurableRegionIdentity;
}

/// The incumbent: in-memory/tokio owned regions on the stable toolchain.
/// Wraps the existing [`AsupersyncRegion`] probe so today's behaviour is
/// preserved exactly while gaining the swappable seam.
pub struct InMemoryRegionRuntime {
    region: AsupersyncRegion,
    outcome: Option<RegionOutcome>,
}

impl InMemoryRegionRuntime {
    #[must_use]
    pub fn new(label: &str) -> Self {
        Self {
            region: AsupersyncRegion::open(label),
            outcome: None,
        }
    }

    /// Marks a terminal outcome. Cancellation is recorded via [`Self::cancel`];
    /// this is for the completed/failed/panicked ends.
    pub fn finish(&mut self, outcome: RegionOutcome) {
        if outcome == RegionOutcome::Cancelled {
            self.cancel();
            return;
        }
        self.outcome.get_or_insert(outcome);
    }
}

impl RegionRuntime for InMemoryRegionRuntime {
    fn runtime_name(&self) -> &'static str {
        "in-memory-tokio"
    }

    fn open(&mut self, label: &str) -> DurableRegionIdentity {
        self.region = AsupersyncRegion::open(label);
        self.outcome = None;
        self.durable_identity()
    }

    fn record_step(
        &mut self,
        label: &str,
        payload: Value,
    ) -> Result<DurableRegionIdentity, String> {
        self.region.record_step(label, payload)?;
        Ok(self.durable_identity())
    }

    fn cancel(&mut self) {
        self.region.cancel();
        self.outcome = Some(RegionOutcome::Cancelled);
    }

    fn outcome(&self) -> Option<RegionOutcome> {
        self.outcome
    }

    fn replay(&self) -> Value {
        self.region.replay()
    }

    fn gate_support(&self) -> RegionGateSupport {
        // Honest self-report: the incumbent records and replays an in-process
        // event sequence and refuses post-cancel steps, but it does NOT
        // propagate cancellation across a real task tree or drain in-flight
        // child work — that is precisely what the candidate must beat.
        RegionGateSupport {
            cancellation_propagation: false,
            durable_identity: true,
            cancellation_drain: false,
            deterministic_replay: true,
        }
    }

    fn durable_identity(&self) -> DurableRegionIdentity {
        DurableRegionIdentity {
            region_id: self.region.region_id,
            event_seq: self.region.event_count() as u64,
        }
    }
}

/// One operation a seeded schedule can apply to a region.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegionOp {
    Step { label: String },
    Cancel,
}

/// Deterministic, seeded exploration of interleaved region operations
/// (the "LabRuntime idea, ported natively" — bead `hsm-3c8` Phase 2 fallback).
///
/// This is NOT asupersync's nightly `LabRuntime`; it is the separable
/// *semantics* — seeded reproducible ordering of concurrent ops — implemented
/// on the stable toolchain so the invariant it guards is testable today. The
/// silent-SIGABRT scope-guard race is exactly the bug class a reproducible
/// interleaving explorer surfaces: a schedule that accepts work on a region
/// after it was cancelled.
///
/// Given N ops, `explore_seeded` deterministically permutes them by `seed`
/// (a Fisher–Yates driven by a splitmix64 stream — no `rand`, no wall clock,
/// so a failing seed reproduces exactly) and replays them against a fresh
/// incumbent region, returning whether the post-cancel invariant held.
#[must_use]
pub fn explore_seeded(ops: &[RegionOp], seed: u64) -> SeededScheduleResult {
    let order = seeded_permutation(ops.len(), seed);
    let mut runtime = InMemoryRegionRuntime::new("lab");
    let mut cancelled = false;
    let mut accepted_after_cancel = false;
    let mut applied = Vec::with_capacity(ops.len());
    for &index in &order {
        match &ops[index] {
            RegionOp::Cancel => {
                runtime.cancel();
                cancelled = true;
            }
            RegionOp::Step { label } => {
                let outcome = runtime.record_step(label, json!({}));
                if cancelled && outcome.is_ok() {
                    // The invariant violation the explorer exists to catch.
                    accepted_after_cancel = true;
                }
            }
        }
        applied.push(index);
    }
    SeededScheduleResult {
        seed,
        order: applied,
        invariant_held: !accepted_after_cancel,
    }
}

/// Outcome of one seeded schedule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeededScheduleResult {
    pub seed: u64,
    /// The exact op order applied — a failing seed's reproduction recipe.
    pub order: Vec<usize>,
    /// True iff no step was accepted after a cancel in this interleaving.
    pub invariant_held: bool,
}

/// Deterministic permutation of `0..n` from `seed`. Pure splitmix64 + in-place
/// Fisher–Yates so the same seed always yields the same order (reproducible
/// failures), with no dependency on `rand` or the wall clock — both of which
/// are banned in this crate's workflow scripts anyway.
fn seeded_permutation(n: usize, seed: u64) -> Vec<usize> {
    let mut order: Vec<usize> = (0..n).collect();
    let mut state = seed;
    let mut next = || {
        // splitmix64
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    };
    for i in (1..n).rev() {
        let j = (next() % (i as u64 + 1)) as usize;
        order.swap(i, j);
    }
    order
}

/// Journals a runtime's durable region identity into Postgres (gate item 2).
///
/// This is the "do NOT trust the crate's own persistence" requirement made
/// concrete: whatever runtime is in play, the caller records
/// `(region_id, event_seq, outcome)` under Company OS tenancy so identity
/// survives process loss under our guarantees. Upsert semantics — `event_seq`
/// only advances, so a stale writer cannot rewind the journaled cursor.
///
/// # Errors
///
/// Returns the underlying SQLx error if the write fails.
pub async fn persist_region_identity(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    run_id: Option<Uuid>,
    runtime: &dyn RegionRuntime,
    label: &str,
) -> Result<(), sqlx::Error> {
    let identity = runtime.durable_identity();
    let outcome = runtime.outcome().map(RegionOutcome::as_str);
    sqlx::query(
        "INSERT INTO company_os_region_identity
             (company_id, region_id, run_id, label, runtime, event_seq, outcome)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         ON CONFLICT (company_id, region_id) DO UPDATE SET
             event_seq = GREATEST(company_os_region_identity.event_seq, EXCLUDED.event_seq),
             outcome = COALESCE(EXCLUDED.outcome, company_os_region_identity.outcome),
             updated_at = now()",
    )
    .bind(company_id)
    .bind(identity.region_id)
    .bind(run_id)
    .bind(label)
    .bind(runtime.runtime_name())
    .bind(i64::try_from(identity.event_seq).unwrap_or(i64::MAX))
    .bind(outcome)
    .execute(pool)
    .await
    .map(|_| ())
}

/// Evidence record comparing a runtime against the promotion gate, shaped to
/// sit alongside `claudedocs/runtime-baseline.json`.
#[must_use]
pub fn gate_evidence(runtime: &dyn RegionRuntime) -> Value {
    let support = runtime.gate_support();
    let identity = runtime.durable_identity();
    json!({
        "schema": "company_os.region_runtime_gate.v1",
        "runtime": runtime.runtime_name(),
        "region_id": identity.region_id,
        "event_seq": identity.event_seq,
        "outcome": runtime.outcome().map(RegionOutcome::as_str),
        "gate": {
            "cancellation_propagation": support.cancellation_propagation,
            "durable_identity": support.durable_identity,
            "cancellation_drain": support.cancellation_drain,
            "deterministic_replay": support.deterministic_replay,
        },
        // Promotion needs ALL four; anything less stays a candidate.
        "gate_satisfied": support.cancellation_propagation
            && support.durable_identity
            && support.cancellation_drain
            && support.deterministic_replay,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ambiguous_outcomes_are_exactly_cancelled_and_panicked() {
        // The load-bearing lattice: unknown-fate outcomes must be ambiguous so
        // the transport fails closed instead of retrying a possible duplicate.
        assert!(RegionOutcome::Cancelled.is_ambiguous());
        assert!(RegionOutcome::Panicked.is_ambiguous());
        assert!(!RegionOutcome::Completed.is_ambiguous());
        assert!(!RegionOutcome::Failed.is_ambiguous());
    }

    #[test]
    fn region_outcomes_map_onto_the_transport_boundary_lattice() {
        // The whole point: a structured runtime TELLS the transport what it
        // currently has to infer. Unknown-fate outcomes must be Ambiguous so
        // a ReconcileOnly transport fails closed instead of duplicating an
        // outbound side effect.
        assert_eq!(boundary_outcome_for(RegionOutcome::Completed), None);
        assert_eq!(
            boundary_outcome_for(RegionOutcome::Cancelled),
            Some(BoundaryOutcome::Ambiguous)
        );
        assert_eq!(
            boundary_outcome_for(RegionOutcome::Panicked),
            Some(BoundaryOutcome::Ambiguous)
        );
        assert_eq!(
            boundary_outcome_for(RegionOutcome::Failed),
            Some(BoundaryOutcome::ProviderRejected { permanent: false })
        );
    }

    #[test]
    fn every_ambiguous_region_outcome_maps_to_an_ambiguous_boundary() {
        // Guards the invariant rather than the four literals: if a new
        // outcome is added and marked ambiguous, its mapping must agree.
        for outcome in [
            RegionOutcome::Completed,
            RegionOutcome::Failed,
            RegionOutcome::Cancelled,
            RegionOutcome::Panicked,
        ] {
            if outcome.is_ambiguous() {
                assert_eq!(
                    boundary_outcome_for(outcome),
                    Some(BoundaryOutcome::Ambiguous),
                    "{outcome:?} is ambiguous but does not map to Ambiguous"
                );
            } else {
                assert_ne!(
                    boundary_outcome_for(outcome),
                    Some(BoundaryOutcome::Ambiguous),
                    "{outcome:?} is not ambiguous but maps to Ambiguous"
                );
            }
        }
    }

    #[test]
    fn outcome_wire_names_are_stable() {
        for (outcome, name) in [
            (RegionOutcome::Completed, "completed"),
            (RegionOutcome::Failed, "failed"),
            (RegionOutcome::Cancelled, "cancelled"),
            (RegionOutcome::Panicked, "panicked"),
        ] {
            assert_eq!(outcome.as_str(), name);
        }
    }

    #[test]
    fn incumbent_records_steps_and_advances_the_replay_cursor() {
        let mut runtime = InMemoryRegionRuntime::new("dispatch");
        let opened = runtime.durable_identity();
        let after = runtime
            .record_step("worker_spawn", json!({ "worker": 1 }))
            .expect("step recorded");
        assert_eq!(after.region_id, opened.region_id);
        assert!(
            after.event_seq > opened.event_seq,
            "event_seq must advance so the journal has a replay cursor"
        );
    }

    #[test]
    fn a_cancelled_region_refuses_new_steps_and_reports_cancelled() {
        let mut runtime = InMemoryRegionRuntime::new("dispatch");
        runtime.record_step("first", json!({})).expect("first step");
        runtime.cancel();
        assert_eq!(runtime.outcome(), Some(RegionOutcome::Cancelled));
        assert!(
            runtime.record_step("after_cancel", json!({})).is_err(),
            "a cancelled region must refuse new work"
        );
        // Idempotent.
        runtime.cancel();
        assert_eq!(runtime.outcome(), Some(RegionOutcome::Cancelled));
    }

    #[test]
    fn finish_records_terminal_outcomes_and_cancel_wins() {
        let mut runtime = InMemoryRegionRuntime::new("r");
        runtime.finish(RegionOutcome::Completed);
        assert_eq!(runtime.outcome(), Some(RegionOutcome::Completed));

        // Routing Cancelled through finish() must take the cancel path, so a
        // cancelled region still refuses subsequent work.
        let mut cancelled = InMemoryRegionRuntime::new("r");
        cancelled.finish(RegionOutcome::Cancelled);
        assert_eq!(cancelled.outcome(), Some(RegionOutcome::Cancelled));
        assert!(cancelled.record_step("nope", json!({})).is_err());
    }

    #[test]
    fn incumbent_does_not_claim_the_gate_it_has_not_earned() {
        let runtime = InMemoryRegionRuntime::new("r");
        let evidence = gate_evidence(&runtime);
        assert_eq!(evidence["runtime"], "in-memory-tokio");
        // The incumbent must NOT report a satisfied gate — that is the whole
        // point of having a candidate to beat.
        assert_eq!(evidence["gate_satisfied"], false);
        assert_eq!(evidence["gate"]["cancellation_propagation"], false);
        assert_eq!(evidence["gate"]["cancellation_drain"], false);
        assert_eq!(evidence["gate"]["deterministic_replay"], true);
        assert_eq!(evidence["gate"]["durable_identity"], true);
    }

    #[test]
    fn replay_is_deterministic_for_the_same_recorded_schedule() {
        let mut runtime = InMemoryRegionRuntime::new("r");
        runtime.record_step("a", json!({ "n": 1 })).unwrap();
        runtime.record_step("b", json!({ "n": 2 })).unwrap();
        let first = runtime.replay();
        let second = runtime.replay();
        assert_eq!(first, second, "replay must be deterministic");
    }

    #[test]
    fn open_resets_identity_and_outcome() {
        let mut runtime = InMemoryRegionRuntime::new("first");
        runtime.record_step("s", json!({})).unwrap();
        runtime.cancel();
        let before = runtime.durable_identity();

        let reopened = runtime.open("second");
        assert_ne!(
            reopened.region_id, before.region_id,
            "a reopened region is a NEW durable identity, not a continuation"
        );
        assert_eq!(runtime.outcome(), None);
        assert!(runtime.record_step("s", json!({})).is_ok());
    }

    #[test]
    fn seeded_permutation_is_deterministic_and_a_valid_permutation() {
        let a = seeded_permutation(8, 42);
        let b = seeded_permutation(8, 42);
        assert_eq!(a, b, "same seed must give the same order");
        assert_ne!(
            seeded_permutation(8, 42),
            seeded_permutation(8, 43),
            "different seeds should generally differ"
        );
        let mut sorted = a.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, (0..8).collect::<Vec<_>>(), "must be a permutation");
    }

    #[test]
    fn no_seeded_interleaving_accepts_a_step_after_cancel() {
        // The scope-guard-race invariant, checked across many reproducible
        // interleavings: a cancel followed (in schedule order) by a step must
        // never accept that step, no matter how the ops are permuted.
        let ops = vec![
            RegionOp::Step { label: "a".into() },
            RegionOp::Step { label: "b".into() },
            RegionOp::Cancel,
            RegionOp::Step { label: "c".into() },
            RegionOp::Step { label: "d".into() },
        ];
        for seed in 0..500u64 {
            let result = explore_seeded(&ops, seed);
            assert!(
                result.invariant_held,
                "invariant violated at seed {seed} with order {:?}",
                result.order
            );
        }
    }

    #[test]
    fn explore_seeded_reproduces_exactly_from_its_reported_seed() {
        let ops = vec![
            RegionOp::Step { label: "x".into() },
            RegionOp::Cancel,
            RegionOp::Step { label: "y".into() },
        ];
        let first = explore_seeded(&ops, 12345);
        let again = explore_seeded(&ops, first.seed);
        assert_eq!(
            first.order, again.order,
            "a reported seed must reproduce its exact schedule"
        );
    }

    async fn company(pool: &sqlx::PgPool) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
               VALUES ($1, 'Region Co', '/tmp/region', '{}')
               RETURNING id"#,
        )
        .bind(format!("region-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn durable_identity_persists_advances_and_records_outcome(pool: sqlx::PgPool) {
        let company_id = company(&pool).await;
        let mut runtime = InMemoryRegionRuntime::new("dispatch");
        let region_id = runtime.durable_identity().region_id;

        persist_region_identity(&pool, company_id, None, &runtime, "dispatch")
            .await
            .unwrap();
        runtime.record_step("worker", json!({})).unwrap();
        persist_region_identity(&pool, company_id, None, &runtime, "dispatch")
            .await
            .unwrap();

        let (seq, outcome): (i64, Option<String>) = sqlx::query_as(
            "SELECT event_seq, outcome FROM company_os_region_identity
             WHERE company_id = $1 AND region_id = $2",
        )
        .bind(company_id)
        .bind(region_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(seq > 0, "event_seq must have advanced across persists");
        assert!(outcome.is_none(), "no terminal outcome yet");

        // Cancel and persist: terminal outcome recorded, seq never rewinds.
        let advanced = seq;
        runtime.cancel();
        persist_region_identity(&pool, company_id, None, &runtime, "dispatch")
            .await
            .unwrap();
        let (final_seq, final_outcome): (i64, Option<String>) = sqlx::query_as(
            "SELECT event_seq, outcome FROM company_os_region_identity
             WHERE company_id = $1 AND region_id = $2",
        )
        .bind(company_id)
        .bind(region_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(final_seq >= advanced, "event_seq must not rewind");
        assert_eq!(final_outcome.as_deref(), Some("cancelled"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_stale_writer_cannot_rewind_the_journaled_cursor(pool: sqlx::PgPool) {
        let company_id = company(&pool).await;
        let mut runtime = InMemoryRegionRuntime::new("r");
        let region_id = runtime.durable_identity().region_id;
        runtime.record_step("a", json!({})).unwrap();
        runtime.record_step("b", json!({})).unwrap();
        persist_region_identity(&pool, company_id, None, &runtime, "r")
            .await
            .unwrap();
        let high: i64 = sqlx::query_scalar(
            "SELECT event_seq FROM company_os_region_identity
             WHERE company_id = $1 AND region_id = $2",
        )
        .bind(company_id)
        .bind(region_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        // A writer replays a LOWER seq for the same region — GREATEST keeps
        // the high-water mark.
        sqlx::query(
            "INSERT INTO company_os_region_identity
                 (company_id, region_id, run_id, label, runtime, event_seq)
             VALUES ($1, $2, NULL, 'r', 'in-memory-tokio', 0)
             ON CONFLICT (company_id, region_id) DO UPDATE SET
                 event_seq = GREATEST(company_os_region_identity.event_seq, EXCLUDED.event_seq)",
        )
        .bind(company_id)
        .bind(region_id)
        .execute(&pool)
        .await
        .unwrap();
        let after: i64 = sqlx::query_scalar(
            "SELECT event_seq FROM company_os_region_identity
             WHERE company_id = $1 AND region_id = $2",
        )
        .bind(company_id)
        .bind(region_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(after, high, "a stale lower seq must not rewind the cursor");
    }

    /// Proves the lattice against the REAL upstream `Outcome`, not a mock:
    /// all four variants map, and the ambiguous pair (Cancelled/Panicked)
    /// reaches `BoundaryOutcome::Ambiguous` end-to-end. Nightly-only.
    #[cfg(feature = "asupersync-runtime")]
    #[test]
    fn asupersync_outcome_maps_onto_the_region_lattice_end_to_end() {
        use asupersync::types::{CancelReason, Outcome, PanicPayload};

        let ok: Outcome<(), ()> = Outcome::ok(());
        let err: Outcome<(), ()> = Outcome::err(());
        let cancelled: Outcome<(), ()> = Outcome::cancelled(CancelReason::default());
        let panicked: Outcome<(), ()> = Outcome::panicked(PanicPayload::new("boom"));

        assert_eq!(
            region_outcome_from_asupersync(&ok),
            RegionOutcome::Completed
        );
        assert_eq!(region_outcome_from_asupersync(&err), RegionOutcome::Failed);
        assert_eq!(
            region_outcome_from_asupersync(&cancelled),
            RegionOutcome::Cancelled
        );
        assert_eq!(
            region_outcome_from_asupersync(&panicked),
            RegionOutcome::Panicked
        );

        // The whole point: upstream Cancelled/Panicked collapse to Ambiguous,
        // so a ReconcileOnly transport fails closed rather than duplicating.
        for outcome in [&cancelled, &panicked] {
            let region = region_outcome_from_asupersync(outcome);
            assert!(region.is_ambiguous());
            assert_eq!(
                boundary_outcome_for(region),
                Some(BoundaryOutcome::Ambiguous)
            );
        }
    }

    #[test]
    fn trait_object_use_keeps_the_seam_swappable() {
        // The seam's purpose: callers hold `&mut dyn RegionRuntime`, so an
        // asupersync-backed impl drops in without touching them.
        let mut runtime = InMemoryRegionRuntime::new("r");
        let handle: &mut dyn RegionRuntime = &mut runtime;
        handle.record_step("via_trait", json!({})).unwrap();
        assert_eq!(handle.runtime_name(), "in-memory-tokio");
        assert!(handle.durable_identity().event_seq > 0);
    }
}
