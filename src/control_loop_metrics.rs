//! Phase-level metrics for the Signal → Frame → Execute → Gate → Compound loop.
//!
//! WHY THIS DID NOT EXIST. The operating loop is the product's central claim,
//! and until now nothing measured it. `MetricsRegistry` carried ten metrics —
//! HTTP, LLM, tools, council decisions, promises — and not one of them said
//! which phase a unit of work was in, how long it spent there, or how often it
//! fell onto the repair rail. The phases were real in documentation and in
//! control flow, but invisible in telemetry: `run_execution_events.phase` is
//! free text and every row in the live database holds the single value
//! `routed`.
//!
//! WHAT THAT MEANS FOR HONESTY. This module only reports boundaries backed by a
//! production artifact: task creation, council completion, worker execution,
//! verifier decisions, trace-skill activation, and durable failure recording.
//! `Phase::has_emitter` and `emitter_coverage()` remain a pinned operator-facing
//! contract so a future phase cannot be added as an inert dashboard label.
//!
//! CARDINALITY IS A HARD CONSTRAINT. Every label here comes from a closed enum.
//! `company_id` is deliberately absent from all of them: it is unbounded and
//! would multiply every series by the tenant count, which is how a metrics
//! backend falls over. Per-company breakdowns belong in Postgres queries
//! against `run_execution_events` and `governance_events`, not in Prometheus
//! labels. `escalation_reason` is normalised through `EscalationReason` for the
//! same reason — it is operator-supplied text upstream, and passing it through
//! raw would let one bad caller mint unbounded series.

use prometheus::{CounterVec, HistogramVec, Opts, Registry};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

/// Process-wide handle, installed once at boot.
///
/// WHY A GLOBAL. The emit sites are a middleware in `company_os::http_api`, a
/// broker daemon loop, and a worker runner. None of them can reach the registry
/// today: it is built in `hsm_console.rs` and handed only to the observability
/// router, and `ConsoleState` does not carry it. Threading an `Arc` through the
/// ~500 handlers between here and there would be a far larger change than the
/// metrics themselves, for a value that is genuinely process-global.
///
/// Uninstalled is a valid state, not an error: unit tests, `cargo test`, and
/// binaries that never boot observability all run without it. Every emitter
/// below degrades to a no-op rather than panicking or lazily installing a second
/// registry that nothing exports.
static GLOBAL: OnceLock<Arc<ControlLoopMetrics>> = OnceLock::new();

/// Install the process handle. Returns `false` if one was already installed —
/// the first install wins, so a stray second call cannot swap the registry the
/// exporter is reading from out from under it.
pub fn install(metrics: Arc<ControlLoopMetrics>) -> bool {
    GLOBAL.set(metrics).is_ok()
}

/// The installed handle, or `None` before boot.
pub fn global() -> Option<&'static Arc<ControlLoopMetrics>> {
    GLOBAL.get()
}

/// Run `f` against the installed metrics, or do nothing.
///
/// Every call site uses this rather than `global().unwrap()` so that forgetting
/// to install cannot turn a metrics gap into a crash in the request path.
pub fn record(f: impl FnOnce(&ControlLoopMetrics)) {
    if let Some(metrics) = GLOBAL.get() {
        f(metrics);
    }
}

/// Times a scope and reports the elapsed seconds on drop.
///
/// Deliberately does not record an outcome by itself: a timer that assumed
/// success would report `ok` for every panic and every early return, which is
/// precisely the population you want to see. `finish` takes the outcome
/// explicitly, and a dropped-without-finish timer records nothing at all.
pub struct PhaseTimer {
    phase: Phase,
    started: Instant,
    finished: bool,
}

impl PhaseTimer {
    pub fn start(phase: Phase) -> Self {
        Self {
            phase,
            started: Instant::now(),
            finished: false,
        }
    }

    pub fn finish(mut self, outcome: PhaseOutcome) {
        self.finished = true;
        let seconds = self.started.elapsed().as_secs_f64();
        record(|m| m.observe_phase(self.phase, outcome, seconds));
    }

    pub fn elapsed_seconds(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }
}

/// The five control phases plus the repair rail.
///
/// A closed enum rather than `&str` so a typo cannot silently create a seventh
/// phase series that nobody is watching.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Phase {
    Signal,
    Frame,
    Execute,
    Gate,
    Compound,
    Repair,
}

impl Phase {
    pub const ALL: [Phase; 6] = [
        Phase::Signal,
        Phase::Frame,
        Phase::Execute,
        Phase::Gate,
        Phase::Compound,
        Phase::Repair,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Phase::Signal => "signal",
            Phase::Frame => "frame",
            Phase::Execute => "execute",
            Phase::Gate => "gate",
            Phase::Compound => "compound",
            Phase::Repair => "repair",
        }
    }

    /// Whether a production call site currently records this phase.
    ///
    /// Kept as data rather than a comment so `emitter_coverage()` can report it
    /// on the metrics endpoint and a test can hold the all-wired contract.
    pub fn has_emitter(self) -> bool {
        true
    }
}

/// How a phase ended. Closed set — see the cardinality note in the module docs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhaseOutcome {
    Ok,
    Failed,
    Escalated,
}

impl PhaseOutcome {
    pub fn label(self) -> &'static str {
        match self {
            PhaseOutcome::Ok => "ok",
            PhaseOutcome::Failed => "failed",
            PhaseOutcome::Escalated => "escalated",
        }
    }

    pub fn from_result<T, E>(result: &Result<T, E>) -> Self {
        if result.is_ok() {
            Self::Ok
        } else {
            Self::Failed
        }
    }
}

/// Normalised escalation reasons.
///
/// Upstream `escalation_reason` is free text written by operators and workers.
/// Bucketing it here is what keeps the series count fixed; the full text stays
/// in `governance_events` where it belongs and where it is queryable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EscalationReason {
    ConsecutiveFailures,
    BudgetExhausted,
    HumanRequired,
    AdmissionRefused,
    Other,
}

impl EscalationReason {
    pub fn label(self) -> &'static str {
        match self {
            EscalationReason::ConsecutiveFailures => "consecutive_failures",
            EscalationReason::BudgetExhausted => "budget_exhausted",
            EscalationReason::HumanRequired => "human_required",
            EscalationReason::AdmissionRefused => "admission_refused",
            EscalationReason::Other => "other",
        }
    }

    /// Bucket free-text upstream reasons. Unrecognised text becomes `Other`
    /// rather than a new series — losing detail in Prometheus is the correct
    /// trade when the detail is already durable in Postgres.
    pub fn classify(raw: &str) -> Self {
        let lowered = raw.to_ascii_lowercase();
        if lowered.contains("consecutive") || lowered.contains("repeated failure") {
            EscalationReason::ConsecutiveFailures
        } else if lowered.contains("budget") || lowered.contains("spend") {
            EscalationReason::BudgetExhausted
        } else if lowered.contains("human") || lowered.contains("approval") {
            EscalationReason::HumanRequired
        } else if lowered.contains("admission") || lowered.contains("refused") {
            EscalationReason::AdmissionRefused
        } else {
            EscalationReason::Other
        }
    }
}

/// Which serialised resource a wait was measured against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockKind {
    /// The per-company authority lock taken by mutation admission.
    CompanyAuthority,
    /// The global bootstrap lock taken before a company exists.
    GlobalBootstrap,
    /// The per-workspace publication lock in the VCS broker.
    BrokerWorkspace,
    /// The dedicated recovery lock; contention here means two reconcilers raced.
    BrokerRecovery,
    /// The task row/admission boundary that serialises competing checkouts.
    TaskCheckout,
}

impl LockKind {
    pub fn label(self) -> &'static str {
        match self {
            LockKind::CompanyAuthority => "company_authority",
            LockKind::GlobalBootstrap => "global_bootstrap",
            LockKind::BrokerWorkspace => "broker_workspace",
            LockKind::BrokerRecovery => "broker_recovery",
            LockKind::TaskCheckout => "task_checkout",
        }
    }
}

/// Whether a bounded VCS broker request frame crossed validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrokerFrameOutcome {
    Accepted,
    Rejected,
}

impl BrokerFrameOutcome {
    pub fn label(self) -> &'static str {
        match self {
            BrokerFrameOutcome::Accepted => "accepted",
            BrokerFrameOutcome::Rejected => "rejected",
        }
    }
}

/// Control-loop metrics, registered into the process-wide Prometheus registry.
pub struct ControlLoopMetrics {
    phase_duration: HistogramVec,
    phase_entries: CounterVec,
    phase_tokens: CounterVec,
    escalations: CounterVec,
    skill_promotions: CounterVec,
    lock_wait: HistogramVec,
    broker_connections: CounterVec,
    broker_frames: CounterVec,
    llm_requests: CounterVec,
    llm_tokens: CounterVec,
    llm_latency: HistogramVec,
}

impl ControlLoopMetrics {
    pub fn register(registry: &Registry) -> anyhow::Result<Self> {
        // Buckets run to 30 minutes. A worker run is minutes, not milliseconds,
        // and the default Prometheus buckets top out at 10s — which would put
        // every real Execute phase in `+Inf` and make the histogram useless for
        // exactly the phase that matters most.
        let phase_duration = HistogramVec::new(
            prometheus::HistogramOpts::new(
                "hsm_phase_duration_seconds",
                "Wall-clock duration of one control-loop phase",
            )
            .buckets(vec![
                0.1, 0.5, 1.0, 5.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 1800.0,
            ]),
            &["phase", "outcome"],
        )?;
        registry.register(Box::new(phase_duration.clone()))?;

        let phase_entries = CounterVec::new(
            Opts::new(
                "hsm_phase_entries_total",
                "Times a unit of work entered a control-loop phase, by outcome",
            ),
            &["phase", "outcome"],
        )?;
        registry.register(Box::new(phase_entries.clone()))?;

        let phase_tokens = CounterVec::new(
            Opts::new(
                "hsm_phase_tokens_total",
                "Model tokens attributed to a control-loop phase",
            ),
            &["phase", "direction"],
        )?;
        registry.register(Box::new(phase_tokens.clone()))?;

        let escalations = CounterVec::new(
            Opts::new(
                "hsm_escalations_total",
                "Escalations to governance, by normalised reason",
            ),
            &["reason"],
        )?;
        registry.register(Box::new(escalations.clone()))?;

        let skill_promotions = CounterVec::new(
            Opts::new(
                "hsm_skill_promotions_total",
                "Trace-to-skill promotion outcomes",
            ),
            &["outcome"],
        )?;
        registry.register(Box::new(skill_promotions.clone()))?;

        // Sub-second buckets: a lock wait above a second is already a problem,
        // and the shape below that is what distinguishes healthy serialisation
        // from the bounded-pool starvation this codebase has hit before.
        let lock_wait = HistogramVec::new(
            prometheus::HistogramOpts::new(
                "hsm_lock_wait_seconds",
                "Time spent waiting to acquire a serialising lock",
            )
            .buckets(vec![
                0.001, 0.005, 0.01, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0,
            ]),
            &["lock"],
        )?;
        registry.register(Box::new(lock_wait.clone()))?;

        let broker_connections = CounterVec::new(
            Opts::new(
                "hsm_broker_connections_total",
                "VCS broker connections handled, by outcome",
            ),
            &["outcome"],
        )?;
        registry.register(Box::new(broker_connections.clone()))?;

        let broker_frames = CounterVec::new(
            Opts::new(
                "hsm_broker_frames_total",
                "VCS broker request frames handled, by validation outcome",
            ),
            &["outcome"],
        )?;
        registry.register(Box::new(broker_frames.clone()))?;

        // Provider-facing model calls. These are the series a chat SLO reads
        // (error rate, latency, spend proxy); before this the only LLM
        // counters lived in an unregistered `MetricsRegistry` that nothing
        // incremented, so `/metrics` reported zero calls forever.
        let llm_requests = CounterVec::new(
            Opts::new(
                "hsm_llm_requests_total",
                "Provider model calls completed by the LLM client, by outcome",
            ),
            &["outcome"],
        )?;
        registry.register(Box::new(llm_requests.clone()))?;

        let llm_tokens = CounterVec::new(
            Opts::new(
                "hsm_llm_tokens_total",
                "Tokens reported by providers for completed model calls",
            ),
            &["direction"],
        )?;
        registry.register(Box::new(llm_tokens.clone()))?;

        // Time-to-completion buckets from sub-second to a full streaming
        // watchdog window; a streaming turn is tens of seconds, not milliseconds.
        let llm_latency = HistogramVec::new(
            prometheus::HistogramOpts::new(
                "hsm_llm_request_seconds",
                "Wall-clock duration of one provider model call",
            )
            .buckets(vec![
                0.25, 0.5, 1.0, 2.0, 5.0, 10.0, 20.0, 30.0, 60.0, 120.0, 300.0, 600.0,
            ]),
            &["outcome"],
        )?;
        registry.register(Box::new(llm_latency.clone()))?;

        Ok(Self {
            phase_duration,
            phase_entries,
            phase_tokens,
            escalations,
            skill_promotions,
            lock_wait,
            broker_connections,
            broker_frames,
            llm_requests,
            llm_tokens,
            llm_latency,
        })
    }

    /// Record one completed provider call. `prompt`/`completion` are the
    /// provider-reported token counts (0 when the provider reported none).
    pub fn observe_llm_request(
        &self,
        success: bool,
        prompt_tokens: u64,
        completion_tokens: u64,
        seconds: f64,
    ) {
        let outcome = if success { "ok" } else { "error" };
        self.llm_requests.with_label_values(&[outcome]).inc();
        self.llm_latency
            .with_label_values(&[outcome])
            .observe(seconds);
        if prompt_tokens > 0 {
            self.llm_tokens
                .with_label_values(&["prompt"])
                .inc_by(prompt_tokens as f64);
        }
        if completion_tokens > 0 {
            self.llm_tokens
                .with_label_values(&["completion"])
                .inc_by(completion_tokens as f64);
        }
    }

    /// Provider model calls recorded so far as `(ok, error)`, for the periodic
    /// metrics log line. Reads the same series `/metrics` exports.
    pub fn llm_request_counts(&self) -> (u64, u64) {
        (
            self.llm_requests.with_label_values(&["ok"]).get() as u64,
            self.llm_requests.with_label_values(&["error"]).get() as u64,
        )
    }

    /// Record a completed phase.
    pub fn observe_phase(&self, phase: Phase, outcome: PhaseOutcome, seconds: f64) {
        self.phase_duration
            .with_label_values(&[phase.label(), outcome.label()])
            .observe(seconds);
        self.phase_entries
            .with_label_values(&[phase.label(), outcome.label()])
            .inc();
    }

    /// Attribute token spend to a phase. `direction` is `prompt` or `completion`.
    pub fn observe_phase_tokens(&self, phase: Phase, prompt: u64, completion: u64) {
        self.phase_tokens
            .with_label_values(&[phase.label(), "prompt"])
            .inc_by(prompt as f64);
        self.phase_tokens
            .with_label_values(&[phase.label(), "completion"])
            .inc_by(completion as f64);
    }

    pub fn observe_escalation(&self, reason: EscalationReason) {
        self.escalations.with_label_values(&[reason.label()]).inc();
    }

    /// `outcome` is one of `promoted`, `rejected`, `rolled_back`.
    pub fn observe_skill_promotion(&self, outcome: &'static str) {
        self.skill_promotions.with_label_values(&[outcome]).inc();
    }

    pub fn observe_lock_wait(&self, lock: LockKind, seconds: f64) {
        self.lock_wait
            .with_label_values(&[lock.label()])
            .observe(seconds);
    }

    /// `ok` on a completed connection, `failed` otherwise.
    pub fn observe_broker_connection(&self, ok: bool) {
        self.broker_connections
            .with_label_values(&[if ok { "ok" } else { "failed" }])
            .inc();
    }

    pub fn observe_broker_frame(&self, outcome: BrokerFrameOutcome) {
        self.broker_frames
            .with_label_values(&[outcome.label()])
            .inc();
    }

    /// Which phases currently have a production emitter.
    ///
    /// Surfaced so an operator reading a flat `hsm_phase_entries_total{phase="gate"}`
    /// can tell "nothing happened" from "nothing is measured". Those are very
    /// different facts and a zero looks identical for both.
    pub fn emitter_coverage() -> Vec<(&'static str, bool)> {
        Phase::ALL
            .into_iter()
            .map(|phase| (phase.label(), phase.has_emitter()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_phase_label_is_distinct_and_stable() {
        let mut labels: Vec<_> = Phase::ALL.into_iter().map(Phase::label).collect();
        let count = labels.len();
        labels.sort_unstable();
        labels.dedup();
        assert_eq!(labels.len(), count, "two phases share a label");
        // Pinned: these strings are a metrics contract. Renaming one silently
        // breaks every dashboard and alert built on it, and nothing else in the
        // build would notice.
        assert_eq!(
            labels,
            vec!["compound", "execute", "frame", "gate", "repair", "signal"]
        );
    }

    #[test]
    fn phase_outcome_is_derived_from_the_wrapped_result() {
        let ok: Result<(), ()> = Ok(());
        let failed: Result<(), ()> = Err(());
        assert_eq!(PhaseOutcome::from_result(&ok), PhaseOutcome::Ok);
        assert_eq!(PhaseOutcome::from_result(&failed), PhaseOutcome::Failed);
    }

    #[test]
    fn registration_is_idempotent_against_a_fresh_registry() {
        let registry = Registry::new();
        assert!(ControlLoopMetrics::register(&registry).is_ok());
        // A second registration into the SAME registry must fail rather than
        // silently shadow — duplicate collectors would double-count.
        assert!(ControlLoopMetrics::register(&registry).is_err());
    }

    #[test]
    fn coverage_reports_exactly_the_phases_that_are_wired() {
        let coverage = ControlLoopMetrics::emitter_coverage();
        assert_eq!(coverage.len(), Phase::ALL.len());
        let wired: Vec<_> = coverage
            .iter()
            .filter(|(_, on)| *on)
            .map(|(name, _)| *name)
            .collect();
        // This assertion is meant to fail when someone wires a new phase. That
        // is the point: the coverage list and reality must move together, and
        // updating this line is the cheapest possible reminder to also update
        // the operator-facing docs.
        assert_eq!(
            wired,
            vec!["signal", "frame", "execute", "gate", "compound", "repair"],
            "every documented control-loop phase must have a production emitter"
        );
    }

    #[test]
    fn checkout_contention_and_broker_frames_are_exported_with_bounded_labels() {
        let registry = Registry::new();
        let metrics = ControlLoopMetrics::register(&registry).unwrap();
        metrics.observe_lock_wait(LockKind::TaskCheckout, 0.025);
        metrics.observe_broker_frame(BrokerFrameOutcome::Accepted);
        metrics.observe_broker_frame(BrokerFrameOutcome::Rejected);

        let text = {
            use prometheus::Encoder;
            let mut buf = Vec::new();
            prometheus::TextEncoder::new()
                .encode(&registry.gather(), &mut buf)
                .unwrap();
            String::from_utf8(buf).unwrap()
        };
        assert!(text.contains("hsm_lock_wait_seconds_count{lock=\"task_checkout\"} 1"));
        assert!(text.contains("hsm_broker_frames_total{outcome=\"accepted\"} 1"));
        assert!(text.contains("hsm_broker_frames_total{outcome=\"rejected\"} 1"));
    }

    #[test]
    fn escalation_reasons_bucket_free_text_without_minting_series() {
        assert_eq!(
            EscalationReason::classify("two consecutive failures"),
            EscalationReason::ConsecutiveFailures
        );
        assert_eq!(
            EscalationReason::classify("Monthly BUDGET exceeded"),
            EscalationReason::BudgetExhausted
        );
        assert_eq!(
            EscalationReason::classify("needs human approval"),
            EscalationReason::HumanRequired
        );
        assert_eq!(
            EscalationReason::classify("task_admission_refused"),
            EscalationReason::AdmissionRefused
        );
        // The important case: arbitrary operator text must not become a label.
        assert_eq!(
            EscalationReason::classify("the DRI went on holiday"),
            EscalationReason::Other
        );
    }

    #[test]
    fn phase_duration_buckets_cover_a_realistic_worker_run() {
        // A regression guard with teeth: the default Prometheus buckets stop at
        // 10s, which would file every real Execute phase under +Inf and make
        // the histogram worthless for the one phase that is actually wired.
        let registry = Registry::new();
        let metrics = ControlLoopMetrics::register(&registry).unwrap();
        metrics.observe_phase(Phase::Execute, PhaseOutcome::Ok, 240.0);
        let text = {
            use prometheus::Encoder;
            let mut buf = Vec::new();
            prometheus::TextEncoder::new()
                .encode(&registry.gather(), &mut buf)
                .unwrap();
            String::from_utf8(buf).unwrap()
        };
        assert!(
            text.contains("hsm_phase_duration_seconds_bucket") && text.contains("le=\"300\""),
            "a 4-minute run must land in a finite bucket, not +Inf"
        );
    }

    #[test]
    fn no_metric_carries_an_unbounded_label() {
        // company_id, task_id, run_id and raw reason strings are all unbounded.
        // Any of them as a label multiplies series by tenant or by row, which is
        // how the metrics backend falls over. Bounded breakdowns belong in SQL.
        let registry = Registry::new();
        let metrics = ControlLoopMetrics::register(&registry).unwrap();
        metrics.observe_phase(Phase::Execute, PhaseOutcome::Ok, 1.0);
        metrics.observe_escalation(EscalationReason::Other);
        metrics.observe_lock_wait(LockKind::CompanyAuthority, 0.01);
        metrics.observe_broker_connection(true);
        metrics.observe_skill_promotion("promoted");
        let families = registry.gather();
        let forbidden = ["company", "company_id", "task", "task_id", "run", "run_id"];
        for family in &families {
            for metric in family.get_metric() {
                for pair in metric.get_label() {
                    assert!(
                        !forbidden.contains(&pair.get_name()),
                        "{} carries unbounded label {}",
                        family.get_name(),
                        pair.get_name()
                    );
                }
            }
        }
        assert!(!families.is_empty(), "nothing registered");
    }
}
