//! `RegionRuntime`: the swappable owned-region runtime seam (bead `hsm-3c8`,
//! Phase 1).
//!
//! Same pattern that worked for the nanocodex adoption: abstract behind a
//! trait in STABLE code, port the shape, keep governance native. Two
//! implementations are anticipated:
//!
//! 1. [`InMemoryRegionRuntime`] — the incumbent tokio/in-memory owned-region
//!    runtime, today's default, on the stable toolchain.
//! 2. [`AsupersyncRegionRuntime`] behind the existing optional
//!    `asupersync-runtime` feature (nightly; `asupersync` 0.3.x needs unstable
//!    Rust and must not raise the Company OS build floor).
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
use sha2::{Digest, Sha256};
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

    /// Ordered event envelopes owned by Company OS for durable replay.
    /// Incumbents without a durable event ledger return no events; candidate
    /// implementations must return a contiguous `seq=1..event_seq` sequence.
    fn durable_events(&self) -> Vec<Value> {
        Vec::new()
    }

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

/// Nightly-only candidate implementation backed by a real upstream
/// asupersync `Runtime` and request-scoped `Cx`.
///
/// Event payloads remain Company OS-owned and are replayed from this adapter,
/// while cancellation and drain are delegated to the isolated upstream
/// runtime bridge. This keeps persistence and replay portable if the
/// candidate is removed later.
#[cfg(feature = "asupersync-runtime")]
pub struct AsupersyncRegionRuntime {
    label: String,
    region_id: Uuid,
    region: Option<super::asupersync_runtime_adapter::AsupersyncWorkerRegion>,
    events: Vec<Value>,
    outcome: Option<RegionOutcome>,
    last_drain: Option<super::asupersync_runtime_adapter::AsupersyncDrainReport>,
    external_lifecycle_attached: bool,
}

#[cfg(feature = "asupersync-runtime")]
impl AsupersyncRegionRuntime {
    /// Opens a real upstream candidate region.
    ///
    /// # Errors
    ///
    /// Returns an error when the upstream runtime cannot be constructed or
    /// its request-scoped `Cx` cannot be registered.
    pub fn new(label: impl Into<String>) -> Result<Self, String> {
        let label = label.into();
        let region = super::asupersync_runtime_adapter::AsupersyncWorkerRegion::open()?;
        Ok(Self::from_open_region(label, region))
    }

    /// Opens a candidate region whose real upstream `Cx` is cancelled with a
    /// timeout reason when the bounded worker execution deadline elapses.
    pub fn new_with_deadline(
        label: impl Into<String>,
        execution_deadline: std::time::Duration,
    ) -> Result<Self, String> {
        let label = label.into();
        let region = super::asupersync_runtime_adapter::AsupersyncWorkerRegion::open_with_deadline(
            execution_deadline,
        )?;
        Ok(Self::from_open_region(label, region))
    }

    fn from_open_region(
        label: String,
        region: super::asupersync_runtime_adapter::AsupersyncWorkerRegion,
    ) -> Self {
        let region_id = region.region_id();
        Self {
            label,
            region_id,
            region: Some(region),
            events: Vec::new(),
            outcome: None,
            last_drain: None,
            external_lifecycle_attached: false,
        }
    }

    /// Confirms that the caller-owned external lifecycle has finished, then
    /// drains the upstream task and verifies runtime quiescence.
    ///
    /// `Cancelled` requests the real upstream `Cx` before cleanup is
    /// acknowledged. Other terminal outcomes describe the caller's work;
    /// the upstream supervision task itself completes normally after cleanup.
    pub fn finish_after_external_cleanup(
        &mut self,
        outcome: RegionOutcome,
        timeout: std::time::Duration,
    ) -> Result<&super::asupersync_runtime_adapter::AsupersyncDrainReport, String> {
        if self.last_drain.is_some() {
            return Err("asupersync candidate region already drained".to_string());
        }
        let mut region = self
            .region
            .take()
            .ok_or_else(|| "asupersync candidate region is not open".to_string())?;
        if outcome == RegionOutcome::Cancelled {
            region.cancellation_handle().request_cancel();
        }
        region.complete_external_cleanup()?;
        let report = region.drain(timeout)?;
        let expected_upstream = if outcome == RegionOutcome::Cancelled {
            super::asupersync_runtime_adapter::WorkerRegionOutcome::Cancelled
        } else {
            super::asupersync_runtime_adapter::WorkerRegionOutcome::Completed
        };
        if report.outcome != expected_upstream {
            return Err(format!(
                "asupersync drain outcome mismatch: expected {expected_upstream:?}, got {:?}",
                report.outcome
            ));
        }
        self.outcome = Some(outcome);
        self.last_drain = Some(report);
        self.external_lifecycle_attached = false;
        Ok(self.last_drain.as_ref().expect("drain report stored"))
    }

    #[must_use]
    pub fn last_drain_report(
        &self,
    ) -> Option<&super::asupersync_runtime_adapter::AsupersyncDrainReport> {
        self.last_drain.as_ref()
    }

    /// Splits out the real upstream cancellation signal used by an external
    /// executor. The handle accepts parent cancellation; the receiver resolves
    /// only after the upstream `Cx` observes it.
    pub fn take_cancellation_bridge(
        &mut self,
    ) -> Result<
        (
            super::asupersync_runtime_adapter::AsupersyncCancellationHandle,
            tokio::sync::oneshot::Receiver<
                super::asupersync_runtime_adapter::AsupersyncCancellationSource,
            >,
        ),
        String,
    > {
        let region = self
            .region
            .as_mut()
            .ok_or_else(|| "asupersync candidate region is not open".to_string())?;
        let handle = region.cancellation_handle();
        let receiver = region.take_cancellation()?;
        self.external_lifecycle_attached = true;
        Ok((handle, receiver))
    }

    fn retire_current_region(&mut self) -> Result<(), String> {
        if self.region.is_some() {
            self.finish_after_external_cleanup(
                self.outcome.unwrap_or(RegionOutcome::Completed),
                std::time::Duration::from_secs(5),
            )?;
        }
        Ok(())
    }
}

#[cfg(feature = "asupersync-runtime")]
impl RegionRuntime for AsupersyncRegionRuntime {
    fn runtime_name(&self) -> &'static str {
        "asupersync-candidate"
    }

    fn open(&mut self, label: &str) -> DurableRegionIdentity {
        self.retire_current_region()
            .expect("existing asupersync candidate region must drain before reopen");
        let replacement = super::asupersync_runtime_adapter::AsupersyncWorkerRegion::open()
            .expect("open replacement asupersync candidate region");
        self.label = label.to_string();
        self.region_id = replacement.region_id();
        self.region = Some(replacement);
        self.events.clear();
        self.outcome = None;
        self.last_drain = None;
        self.external_lifecycle_attached = false;
        self.durable_identity()
    }

    fn record_step(
        &mut self,
        label: &str,
        payload: Value,
    ) -> Result<DurableRegionIdentity, String> {
        if self.region.is_none() {
            return Err("asupersync candidate region is drained".to_string());
        }
        if self.outcome.is_some() {
            return Err("asupersync candidate region is terminal".to_string());
        }
        let seq = self.events.len() as u64 + 1;
        self.events.push(json!({
            "seq": seq,
            "label": label,
            "payload": payload,
        }));
        Ok(self.durable_identity())
    }

    fn cancel(&mut self) {
        if self.outcome.is_some() {
            return;
        }
        if let Some(region) = self.region.as_ref() {
            region.cancellation_handle().request_cancel();
            self.outcome = Some(RegionOutcome::Cancelled);
        }
    }

    fn outcome(&self) -> Option<RegionOutcome> {
        self.outcome
    }

    fn replay(&self) -> Value {
        json!({
            "schema": "company_os.asupersync_region_replay.v1",
            "runtime": self.runtime_name(),
            "label": self.label,
            "region_id": self.region_id,
            "events": self.events,
            "outcome": self.outcome.map(RegionOutcome::as_str),
        })
    }

    fn durable_events(&self) -> Vec<Value> {
        self.events.clone()
    }

    fn gate_support(&self) -> RegionGateSupport {
        RegionGateSupport {
            cancellation_propagation: true,
            durable_identity: true,
            cancellation_drain: true,
            deterministic_replay: true,
        }
    }

    fn durable_identity(&self) -> DurableRegionIdentity {
        DurableRegionIdentity {
            region_id: self.region_id,
            event_seq: self.events.len() as u64,
        }
    }
}

#[cfg(feature = "asupersync-runtime")]
impl Drop for AsupersyncRegionRuntime {
    fn drop(&mut self) {
        // This bookkeeping implementation has no external process attached;
        // retire its supervision task so dropping a test/caller cannot leave
        // an upstream worker thread behind. The coding-worker integration
        // separately acknowledges cleanup only after process-group finality.
        if !self.external_lifecycle_attached {
            if let Err(error) = self.retire_current_region() {
                tracing::warn!(
                    region_id = %self.region_id,
                    %error,
                    "asupersync region failed to drain on drop; a worker thread may be stranded"
                );
            }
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
pub fn persist_region_identity<'a>(
    pool: &'a sqlx::PgPool,
    company_id: Uuid,
    run_id: Option<Uuid>,
    runtime: &dyn RegionRuntime,
    label: &str,
) -> impl std::future::Future<Output = Result<(), sqlx::Error>> + Send + 'a {
    let identity = runtime.durable_identity();
    let outcome = runtime.outcome().map(RegionOutcome::as_str);
    let runtime_name = runtime.runtime_name();
    let label = label.to_string();
    async move {
        // Fail closed on overflow rather than silently clamping to a sentinel
        // (i64::MAX), matching snapshot_region_replay's identical guard on
        // the same `event_seq` conversion.
        let event_seq = i64::try_from(identity.event_seq)
            .map_err(|_| replay_protocol_error("durable region identity cursor exceeds BIGINT"))?;
        sqlx::query(
            "INSERT INTO company_os_region_identity
             (company_id, region_id, run_id, label, runtime, event_seq, outcome)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         ON CONFLICT (company_id, region_id) DO UPDATE SET
             event_seq = GREATEST(company_os_region_identity.event_seq, EXCLUDED.event_seq),
             outcome = COALESCE(company_os_region_identity.outcome, EXCLUDED.outcome),
             updated_at = now()
         WHERE company_os_region_identity.run_id IS NOT DISTINCT FROM EXCLUDED.run_id
           AND company_os_region_identity.label = EXCLUDED.label
           AND company_os_region_identity.runtime = EXCLUDED.runtime
           AND (company_os_region_identity.outcome IS NULL
                OR EXCLUDED.outcome IS NULL
                OR company_os_region_identity.outcome = EXCLUDED.outcome)",
        )
        .bind(company_id)
        .bind(identity.region_id)
        .bind(run_id)
        .bind(label)
        .bind(runtime_name)
        .bind(event_seq)
        .bind(outcome)
        .execute(pool)
        .await
        .and_then(|result| {
            if result.rows_affected() == 1 {
                Ok(())
            } else {
                Err(replay_protocol_error(
                    "durable region identity conflicts with its existing binding or terminal outcome",
                ))
            }
        })
    }
}

const MAX_DURABLE_EVENT_PAYLOAD_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone)]
struct DurableReplayEvent {
    seq: i64,
    label: String,
    payload: Value,
    digest: String,
}

#[derive(Debug, Clone)]
struct DurableReplaySnapshot {
    region_id: Uuid,
    event_seq: i64,
    runtime: String,
    label: String,
    outcome: Option<String>,
    events: Vec<DurableReplayEvent>,
}

fn replay_protocol_error(message: impl Into<String>) -> sqlx::Error {
    sqlx::Error::Protocol(message.into())
}

fn validate_replay_label(kind: &str, label: &str, max_chars: usize) -> Result<(), sqlx::Error> {
    let length = label.trim().chars().count();
    if length == 0 || length > max_chars {
        return Err(replay_protocol_error(format!(
            "durable region replay {kind} must contain 1..={max_chars} non-whitespace characters"
        )));
    }
    Ok(())
}

fn replay_event_envelope(seq: i64, label: &str, payload: &Value) -> Value {
    json!({
        "seq": seq,
        "label": label,
        "payload": payload,
    })
}

fn replay_event_digest(seq: i64, label: &str, payload: &Value) -> Result<String, sqlx::Error> {
    let envelope = replay_event_envelope(seq, label, payload);
    let encoded = serde_json::to_vec(&envelope).map_err(|error| {
        replay_protocol_error(format!(
            "durable region replay event is not serializable: {error}"
        ))
    })?;
    Ok(format!("{:x}", Sha256::digest(encoded)))
}

fn snapshot_region_replay(
    runtime: &dyn RegionRuntime,
    label: &str,
) -> Result<DurableReplaySnapshot, sqlx::Error> {
    validate_replay_label("region label", label, 256)?;
    validate_replay_label("runtime name", runtime.runtime_name(), 64)?;
    let identity = runtime.durable_identity();
    let event_seq = i64::try_from(identity.event_seq)
        .map_err(|_| replay_protocol_error("durable region replay cursor exceeds BIGINT"))?;
    let raw_events = runtime.durable_events();
    if raw_events.len() as u64 != identity.event_seq {
        return Err(replay_protocol_error(format!(
            "durable region replay cursor {} disagrees with {} event envelopes",
            identity.event_seq,
            raw_events.len()
        )));
    }

    let mut events = Vec::with_capacity(raw_events.len());
    for (index, event) in raw_events.into_iter().enumerate() {
        let object = event.as_object().ok_or_else(|| {
            replay_protocol_error("durable region replay event must be a JSON object")
        })?;
        if object.len() != 3
            || !object.contains_key("seq")
            || !object.contains_key("label")
            || !object.contains_key("payload")
        {
            return Err(replay_protocol_error(
                "durable region replay event must contain exactly seq, label, and payload",
            ));
        }
        let expected = i64::try_from(index + 1)
            .map_err(|_| replay_protocol_error("durable region replay sequence exceeds BIGINT"))?;
        let seq = object
            .get("seq")
            .and_then(Value::as_u64)
            .and_then(|value| i64::try_from(value).ok())
            .ok_or_else(|| {
                replay_protocol_error("durable region replay seq must be a positive integer")
            })?;
        if seq != expected {
            return Err(replay_protocol_error(format!(
                "durable region replay sequence gap: expected {expected}, got {seq}"
            )));
        }
        let event_label = object
            .get("label")
            .and_then(Value::as_str)
            .ok_or_else(|| replay_protocol_error("durable region replay label must be a string"))?
            .to_string();
        validate_replay_label("event label", &event_label, 256)?;
        let payload = object
            .get("payload")
            .cloned()
            .ok_or_else(|| replay_protocol_error("durable region replay payload is required"))?;
        let payload_bytes = serde_json::to_vec(&payload).map_err(|error| {
            replay_protocol_error(format!(
                "durable region replay payload is not serializable: {error}"
            ))
        })?;
        if payload_bytes.len() > MAX_DURABLE_EVENT_PAYLOAD_BYTES {
            return Err(replay_protocol_error(format!(
                "durable region replay payload exceeds {MAX_DURABLE_EVENT_PAYLOAD_BYTES} bytes"
            )));
        }
        let digest = replay_event_digest(seq, &event_label, &payload)?;
        events.push(DurableReplayEvent {
            seq,
            label: event_label,
            payload,
            digest,
        });
    }

    Ok(DurableReplaySnapshot {
        region_id: identity.region_id,
        event_seq,
        runtime: runtime.runtime_name().to_string(),
        label: label.to_string(),
        outcome: runtime
            .outcome()
            .map(RegionOutcome::as_str)
            .map(str::to_string),
        events,
    })
}

/// Atomically persists Company OS-owned identity and ordered replay events.
///
/// Existing prefixes are idempotent, stale prefixes cannot rewind the cursor,
/// and any same-sequence content or terminal-outcome disagreement fails closed.
pub fn persist_region_replay<'a>(
    pool: &'a sqlx::PgPool,
    company_id: Uuid,
    run_id: Option<Uuid>,
    runtime: &dyn RegionRuntime,
    label: &str,
) -> impl std::future::Future<Output = Result<(), sqlx::Error>> + Send + 'a {
    let snapshot = snapshot_region_replay(runtime, label);
    async move {
        let snapshot = snapshot?;
        let mut tx = pool.begin().await?;
        sqlx::query(
            "INSERT INTO company_os_region_identity
                 (company_id, region_id, run_id, label, runtime, event_seq, outcome)
             VALUES ($1, $2, $3, $4, $5, 0, NULL)
             ON CONFLICT (company_id, region_id) DO NOTHING",
        )
        .bind(company_id)
        .bind(snapshot.region_id)
        .bind(run_id)
        .bind(&snapshot.label)
        .bind(&snapshot.runtime)
        .execute(&mut *tx)
        .await?;

        let (stored_run_id, stored_label, stored_runtime, stored_seq, stored_outcome): (
            Option<Uuid>,
            String,
            String,
            i64,
            Option<String>,
        ) = sqlx::query_as(
            "SELECT run_id, label, runtime, event_seq, outcome
             FROM company_os_region_identity
             WHERE company_id=$1 AND region_id=$2
             FOR UPDATE",
        )
        .bind(company_id)
        .bind(snapshot.region_id)
        .fetch_one(&mut *tx)
        .await?;
        if stored_run_id != run_id
            || stored_label != snapshot.label
            || stored_runtime != snapshot.runtime
        {
            return Err(replay_protocol_error(
                "durable region identity conflicts with the existing company/run/label/runtime binding",
            ));
        }
        if stored_seq < 0 {
            return Err(replay_protocol_error(
                "stored durable region cursor is negative",
            ));
        }
        if let (Some(stored), Some(incoming)) = (&stored_outcome, &snapshot.outcome) {
            if stored != incoming {
                return Err(replay_protocol_error(format!(
                    "durable region terminal outcome conflict: stored={stored}, incoming={incoming}"
                )));
            }
        }
        let final_outcome = stored_outcome.or(snapshot.outcome.clone());
        let target_seq = stored_seq.max(snapshot.event_seq);

        for event in &snapshot.events {
            sqlx::query(
                "INSERT INTO company_os_region_events
                     (company_id, region_id, event_seq, label, payload, event_digest)
                 VALUES ($1, $2, $3, $4, $5, $6)
                 ON CONFLICT (company_id, region_id, event_seq) DO NOTHING",
            )
            .bind(company_id)
            .bind(snapshot.region_id)
            .bind(event.seq)
            .bind(&event.label)
            .bind(&event.payload)
            .bind(&event.digest)
            .execute(&mut *tx)
            .await?;
            let (label, payload, digest): (String, Value, String) = sqlx::query_as(
                "SELECT label, payload, event_digest
                 FROM company_os_region_events
                 WHERE company_id=$1 AND region_id=$2 AND event_seq=$3",
            )
            .bind(company_id)
            .bind(snapshot.region_id)
            .bind(event.seq)
            .fetch_one(&mut *tx)
            .await?;
            if label != event.label || payload != event.payload || digest != event.digest {
                return Err(replay_protocol_error(format!(
                    "durable region event conflict at sequence {}",
                    event.seq
                )));
            }
        }

        let (event_count, min_seq, max_seq): (i64, Option<i64>, Option<i64>) = sqlx::query_as(
            "SELECT COUNT(*), MIN(event_seq), MAX(event_seq)
             FROM company_os_region_events
             WHERE company_id=$1 AND region_id=$2",
        )
        .bind(company_id)
        .bind(snapshot.region_id)
        .fetch_one(&mut *tx)
        .await?;
        let complete = if target_seq == 0 {
            event_count == 0 && min_seq.is_none() && max_seq.is_none()
        } else {
            event_count == target_seq && min_seq == Some(1) && max_seq == Some(target_seq)
        };
        if !complete {
            return Err(replay_protocol_error(format!(
                "durable region replay is incomplete: cursor={target_seq}, count={event_count}, min={min_seq:?}, max={max_seq:?}"
            )));
        }

        sqlx::query(
            "UPDATE company_os_region_identity
             SET event_seq=$3, outcome=$4, updated_at=now()
             WHERE company_id=$1 AND region_id=$2",
        )
        .bind(company_id)
        .bind(snapshot.region_id)
        .bind(target_seq)
        .bind(final_outcome)
        .execute(&mut *tx)
        .await?;
        tx.commit().await
    }
}

/// Loads and verifies a deterministic Company OS-owned region replay.
///
/// Returns `None` when the `(company_id, region_id)` binding does not exist;
/// gaps, cursor disagreement, or digest corruption fail closed.
pub async fn load_region_replay(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    region_id: Uuid,
) -> Result<Option<Value>, sqlx::Error> {
    let identity: Option<(String, String, i64, Option<String>)> = sqlx::query_as(
        "SELECT label, runtime, event_seq, outcome
         FROM company_os_region_identity
         WHERE company_id=$1 AND region_id=$2",
    )
    .bind(company_id)
    .bind(region_id)
    .fetch_optional(pool)
    .await?;
    let Some((label, runtime, cursor, outcome)) = identity else {
        return Ok(None);
    };
    validate_replay_label("region label", &label, 256)?;
    validate_replay_label("runtime name", &runtime, 64)?;
    if cursor < 0 {
        return Err(replay_protocol_error(
            "stored durable region cursor is negative",
        ));
    }
    let rows: Vec<(i64, String, Value, String)> = sqlx::query_as(
        "SELECT event_seq, label, payload, event_digest
         FROM company_os_region_events
         WHERE company_id=$1 AND region_id=$2
         ORDER BY event_seq",
    )
    .bind(company_id)
    .bind(region_id)
    .fetch_all(pool)
    .await?;
    if i64::try_from(rows.len()).ok() != Some(cursor) {
        return Err(replay_protocol_error(format!(
            "durable region replay cursor {cursor} disagrees with {} stored events",
            rows.len()
        )));
    }
    let mut events = Vec::with_capacity(rows.len());
    for (index, (seq, event_label, payload, stored_digest)) in rows.into_iter().enumerate() {
        let expected = i64::try_from(index + 1)
            .map_err(|_| replay_protocol_error("durable region replay sequence exceeds BIGINT"))?;
        if seq != expected {
            return Err(replay_protocol_error(format!(
                "durable region replay sequence gap: expected {expected}, got {seq}"
            )));
        }
        validate_replay_label("event label", &event_label, 256)?;
        let payload_bytes = serde_json::to_vec(&payload).map_err(|error| {
            replay_protocol_error(format!(
                "durable region replay payload is not serializable: {error}"
            ))
        })?;
        if payload_bytes.len() > MAX_DURABLE_EVENT_PAYLOAD_BYTES {
            return Err(replay_protocol_error(format!(
                "durable region replay payload exceeds {MAX_DURABLE_EVENT_PAYLOAD_BYTES} bytes"
            )));
        }
        let calculated = replay_event_digest(seq, &event_label, &payload)?;
        if stored_digest != calculated {
            return Err(replay_protocol_error(format!(
                "durable region replay digest mismatch at sequence {seq}"
            )));
        }
        events.push(replay_event_envelope(seq, &event_label, &payload));
    }
    Ok(Some(json!({
        "schema": "company_os.asupersync_region_replay.v1",
        "runtime": runtime,
        "label": label,
        "region_id": region_id,
        "events": events,
        "outcome": outcome,
    })))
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

    #[derive(Clone)]
    struct TestDurableRuntime {
        region_id: Uuid,
        label: String,
        events: Vec<Value>,
        outcome: Option<RegionOutcome>,
    }

    impl TestDurableRuntime {
        fn new(label: &str) -> Self {
            Self {
                region_id: Uuid::new_v4(),
                label: label.to_string(),
                events: Vec::new(),
                outcome: None,
            }
        }

        fn finish(&mut self, outcome: RegionOutcome) {
            self.outcome = Some(outcome);
        }
    }

    impl RegionRuntime for TestDurableRuntime {
        fn runtime_name(&self) -> &'static str {
            "test-durable"
        }

        fn open(&mut self, label: &str) -> DurableRegionIdentity {
            self.region_id = Uuid::new_v4();
            self.label = label.to_string();
            self.events.clear();
            self.outcome = None;
            self.durable_identity()
        }

        fn record_step(
            &mut self,
            label: &str,
            payload: Value,
        ) -> Result<DurableRegionIdentity, String> {
            if self.outcome.is_some() {
                return Err("test region is terminal".to_string());
            }
            self.events.push(json!({
                "seq": self.events.len() + 1,
                "label": label,
                "payload": payload,
            }));
            Ok(self.durable_identity())
        }

        fn cancel(&mut self) {
            self.outcome = Some(RegionOutcome::Cancelled);
        }

        fn outcome(&self) -> Option<RegionOutcome> {
            self.outcome
        }

        fn replay(&self) -> Value {
            json!({
                "schema": "company_os.asupersync_region_replay.v1",
                "runtime": self.runtime_name(),
                "label": self.label,
                "region_id": self.region_id,
                "events": self.events,
                "outcome": self.outcome.map(RegionOutcome::as_str),
            })
        }

        fn durable_events(&self) -> Vec<Value> {
            self.events.clone()
        }

        fn gate_support(&self) -> RegionGateSupport {
            RegionGateSupport {
                cancellation_propagation: true,
                durable_identity: true,
                cancellation_drain: true,
                deterministic_replay: true,
            }
        }

        fn durable_identity(&self) -> DurableRegionIdentity {
            DurableRegionIdentity {
                region_id: self.region_id,
                event_seq: self.events.len() as u64,
            }
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn durable_replay_round_trip_is_byte_equivalent_after_restart(pool: sqlx::PgPool) {
        let company_id = company(&pool).await;
        let run_id = Uuid::new_v4();
        let mut runtime = TestDurableRuntime::new("coding-worker");
        runtime
            .record_step("coding_worker_admitted", json!({ "generation": 7 }))
            .unwrap();
        runtime
            .record_step(
                "external_cleanup_confirmed",
                json!({ "direct_child_reaped": true }),
            )
            .unwrap();
        runtime.finish(RegionOutcome::Completed);

        persist_region_replay(&pool, company_id, Some(run_id), &runtime, "coding-worker")
            .await
            .unwrap();
        let loaded = load_region_replay(&pool, company_id, runtime.region_id)
            .await
            .unwrap()
            .expect("persisted replay");
        assert_eq!(
            serde_json::to_vec(&loaded).unwrap(),
            serde_json::to_vec(&runtime.replay()).unwrap(),
            "restart readback must reproduce the exact deterministic replay"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn stale_replay_prefix_cannot_rewind_or_replace_events(pool: sqlx::PgPool) {
        let company_id = company(&pool).await;
        let mut full = TestDurableRuntime::new("coding-worker");
        full.record_step("one", json!({ "n": 1 })).unwrap();
        full.record_step("two", json!({ "n": 2 })).unwrap();
        persist_region_replay(&pool, company_id, None, &full, "coding-worker")
            .await
            .unwrap();

        let mut stale = full.clone();
        stale.events.truncate(1);
        persist_region_replay(&pool, company_id, None, &stale, "coding-worker")
            .await
            .unwrap();
        let loaded = load_region_replay(&pool, company_id, full.region_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(loaded, full.replay());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn conflicting_event_or_terminal_outcome_fails_closed(pool: sqlx::PgPool) {
        let company_id = company(&pool).await;
        let mut original = TestDurableRuntime::new("coding-worker");
        original.record_step("one", json!({ "n": 1 })).unwrap();
        original.finish(RegionOutcome::Completed);
        persist_region_replay(&pool, company_id, None, &original, "coding-worker")
            .await
            .unwrap();

        let mut conflicting_event = original.clone();
        conflicting_event.events[0]["payload"] = json!({ "n": 99 });
        assert!(persist_region_replay(
            &pool,
            company_id,
            None,
            &conflicting_event,
            "coding-worker"
        )
        .await
        .is_err());

        let mut conflicting_outcome = original.clone();
        conflicting_outcome.outcome = Some(RegionOutcome::Failed);
        assert!(persist_region_replay(
            &pool,
            company_id,
            None,
            &conflicting_outcome,
            "coding-worker"
        )
        .await
        .is_err());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn replay_readback_rejects_gap_digest_corruption_and_cross_company_access(
        pool: sqlx::PgPool,
    ) {
        let company_id = company(&pool).await;
        let other_company_id = company(&pool).await;
        let region_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO company_os_region_identity
                 (company_id, region_id, label, runtime, event_seq)
             VALUES ($1,$2,'coding-worker','test-durable',2)",
        )
        .bind(company_id)
        .bind(region_id)
        .execute(&pool)
        .await
        .unwrap();
        for seq in [1_i64, 3_i64] {
            let label = format!("event-{seq}");
            let payload = json!({ "n": seq });
            let digest = replay_event_digest(seq, &label, &payload).unwrap();
            sqlx::query(
                "INSERT INTO company_os_region_events
                     (company_id,region_id,event_seq,label,payload,event_digest)
                 VALUES ($1,$2,$3,$4,$5,$6)",
            )
            .bind(company_id)
            .bind(region_id)
            .bind(seq)
            .bind(label)
            .bind(payload)
            .bind(digest)
            .execute(&pool)
            .await
            .unwrap();
        }
        assert!(load_region_replay(&pool, company_id, region_id)
            .await
            .is_err());
        assert!(
            load_region_replay(&pool, other_company_id, region_id)
                .await
                .unwrap()
                .is_none(),
            "a foreign company must not observe another tenant's replay"
        );

        let corrupt_region_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO company_os_region_identity
                 (company_id, region_id, label, runtime, event_seq)
             VALUES ($1,$2,'coding-worker','test-durable',1)",
        )
        .bind(company_id)
        .bind(corrupt_region_id)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO company_os_region_events
                 (company_id,region_id,event_seq,label,payload,event_digest)
             VALUES ($1,$2,1,'event','{}','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa')",
        )
        .bind(company_id)
        .bind(corrupt_region_id)
        .execute(&pool)
        .await
        .unwrap();
        assert!(load_region_replay(&pool, company_id, corrupt_region_id)
            .await
            .is_err());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn replay_events_are_append_only_but_company_cascade_is_supported(pool: sqlx::PgPool) {
        let company_id = company(&pool).await;
        let mut runtime = TestDurableRuntime::new("coding-worker");
        runtime.record_step("one", json!({})).unwrap();
        persist_region_replay(&pool, company_id, None, &runtime, "coding-worker")
            .await
            .unwrap();

        let update = sqlx::query(
            "UPDATE company_os_region_events SET label='changed'
             WHERE company_id=$1 AND region_id=$2 AND event_seq=1",
        )
        .bind(company_id)
        .bind(runtime.region_id)
        .execute(&pool)
        .await;
        assert!(update.is_err(), "durable replay events must reject updates");
        let delete = sqlx::query(
            "DELETE FROM company_os_region_events
             WHERE company_id=$1 AND region_id=$2 AND event_seq=1",
        )
        .bind(company_id)
        .bind(runtime.region_id)
        .execute(&pool)
        .await;
        assert!(
            delete.is_err(),
            "durable replay events must reject direct deletes"
        );

        sqlx::query("DELETE FROM companies WHERE id=$1")
            .bind(company_id)
            .execute(&pool)
            .await
            .expect("company erasure must cascade through durable replay events");
        let remaining: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM company_os_region_events WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(remaining, 0);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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

    #[cfg(feature = "asupersync-runtime")]
    #[test]
    fn real_asupersync_candidate_implements_the_full_region_runtime_gate() {
        let mut runtime = AsupersyncRegionRuntime::new("candidate").expect("candidate runtime");
        let opened = runtime.durable_identity();
        let advanced = runtime
            .record_step("dispatch", json!({ "worker": 1 }))
            .expect("record candidate step");
        assert_eq!(advanced.region_id, opened.region_id);
        assert_eq!(advanced.event_seq, 1);
        assert_eq!(runtime.replay(), runtime.replay());

        let evidence = gate_evidence(&runtime);
        assert_eq!(evidence["runtime"], "asupersync-candidate");
        assert_eq!(evidence["gate_satisfied"], true);

        runtime.cancel();
        assert_eq!(runtime.outcome(), Some(RegionOutcome::Cancelled));
        assert!(runtime.record_step("after-cancel", json!({})).is_err());
        let report = runtime
            .finish_after_external_cleanup(
                RegionOutcome::Cancelled,
                std::time::Duration::from_secs(2),
            )
            .expect("candidate drain");
        assert_eq!(
            report.outcome,
            super::super::asupersync_runtime_adapter::WorkerRegionOutcome::Cancelled
        );
        assert!(report.external_cleanup_confirmed);
        assert!(report.runtime_quiescent);
    }

    #[cfg(feature = "asupersync-runtime")]
    #[test]
    fn candidate_reopen_drains_old_region_and_resets_durable_identity() {
        let mut runtime = AsupersyncRegionRuntime::new("first").expect("candidate runtime");
        runtime.record_step("a", json!({})).unwrap();
        let first = runtime.durable_identity();

        let second = runtime.open("second");
        assert_ne!(first.region_id, second.region_id);
        assert_eq!(second.event_seq, 0);
        assert_eq!(runtime.outcome(), None);
        assert!(runtime.last_drain_report().is_none());
        assert!(runtime.record_step("b", json!({})).is_ok());
    }
}
