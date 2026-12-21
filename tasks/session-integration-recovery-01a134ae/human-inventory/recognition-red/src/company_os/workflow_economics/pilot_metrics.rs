//! Pilot metrics collector for the `production_readiness` evidence contract.
//!
//! # Why this exists
//!
//! [`production_readiness_contract`](crate::company_os::production_readiness) names seven
//! `metrics_to_capture` and lists `proven_40_60_percent_savings` under
//! `forbidden_claims_without_pilot_data`. Those seven names existed only as string
//! literals in the contract and its test: nothing collected them. Every efficiency
//! claim about Company OS was therefore plausible but unmeasured.
//!
//! This module collects them, and does so *per arm* of an A/B on the
//! self-improvement loop, so the result can distinguish "the system got faster"
//! from "the learned-evidence injection made it faster".
//!
//! # The arm
//!
//! [`LearnedEvidenceInjection`](crate::company_os::self_improvement::LearnedEvidenceInjection)
//! is recorded into `agent_run_traces.context_snapshot` at the moment the prompt
//! is built. `treatment` means applied self-improvement patches actually reached
//! the prompt; `control` means they did not. Runs with no recorded arm — resumed
//! runs, and every run predating the arm signal — are excluded rather than
//! assumed, and reported as `unassigned_runs`.
//!
//! # What this module will not do
//!
//! It will not emit an effect estimate from one arm, from an underpowered
//! sample, or from a metric it did not observe. `effect` is `None` with a stated
//! `withheld_reason` in those cases, and the caller gets a
//! [`CompletenessGrade`] rather than a number. Arithmetic here is deterministic
//! and model-free, matching the parent module's contract.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

use super::{CompletenessGrade, ProvenanceClass, UnknownReason};

pub const PILOT_CONTRACT_VERSION: &str = "pilot-metrics.contract.v1";

/// Minimum runs *per arm* before any effect estimate is emitted.
///
/// This is a floor against reading noise as signal, not a statistical power
/// calculation: a difference computed from a handful of runs is not evidence,
/// and the contract forbids savings claims without pilot data.
pub const MIN_RUNS_PER_ARM: i64 = 10;

/// The seven metrics named by `production_readiness_contract().metrics_to_capture`.
///
/// `contract_name` values are the contract's exact strings. A test asserts the
/// two lists agree, so renaming one side without the other fails the build
/// rather than silently leaving a metric uncollected.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PilotMetric {
    ManualBaselineMinutes,
    AgentRuntimeMinutes,
    HumanInterventions,
    ToolCalls,
    ErrorCountBeforeAfter,
    RollbackOrRecoveryTime,
    EstimatedCostPerRun,
}

impl PilotMetric {
    pub const ALL: [PilotMetric; 7] = [
        PilotMetric::ManualBaselineMinutes,
        PilotMetric::AgentRuntimeMinutes,
        PilotMetric::HumanInterventions,
        PilotMetric::ToolCalls,
        PilotMetric::ErrorCountBeforeAfter,
        PilotMetric::RollbackOrRecoveryTime,
        PilotMetric::EstimatedCostPerRun,
    ];

    /// Exact contract string from `metrics_to_capture`.
    pub fn contract_name(self) -> &'static str {
        match self {
            PilotMetric::ManualBaselineMinutes => "manual_baseline_minutes",
            PilotMetric::AgentRuntimeMinutes => "agent_runtime_minutes",
            PilotMetric::HumanInterventions => "human_interventions",
            PilotMetric::ToolCalls => "tool_calls",
            PilotMetric::ErrorCountBeforeAfter => "error_count_before_after",
            PilotMetric::RollbackOrRecoveryTime => "rollback_or_recovery_time",
            PilotMetric::EstimatedCostPerRun => "estimated_cost_per_run",
        }
    }

    /// How this metric is known — deliberately explicit, because the seven are
    /// not equally trustworthy.
    pub fn provenance(self) -> ProvenanceClass {
        match self {
            // Human testimony about a human process. There is no ledger for it.
            PilotMetric::ManualBaselineMinutes => ProvenanceClass::OperatorSupplied,
            // Read directly off durable run ledgers.
            PilotMetric::AgentRuntimeMinutes
            | PilotMetric::ToolCalls
            | PilotMetric::ErrorCountBeforeAfter
            | PilotMetric::EstimatedCostPerRun => ProvenanceClass::Observed,
            // Approvals are joined to runs through a text subject_id, and
            // hitl_override_events carry no run linkage at all, so the count is
            // reconstructed rather than observed.
            PilotMetric::HumanInterventions => ProvenanceClass::Derived,
            // Recovery duration is reconstructed by joining the recovery outbox
            // to the run's task, and only covers recoveries that ran through
            // that outbox.
            PilotMetric::RollbackOrRecoveryTime => ProvenanceClass::Derived,
        }
    }

    /// Whether a smaller value is the better outcome. Used only for labelling
    /// the direction of a difference, never for deciding significance.
    pub fn lower_is_better(self) -> bool {
        true
    }
}

/// Per-run rows collapse into one of these per (arm, stratum).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ArmAggregate {
    pub arm: String,
    pub stratum: String,
    pub runs: i64,
    /// Mean wall-clock minutes per run. `None` when no run in the cell recorded latency.
    pub agent_runtime_minutes: Option<f64>,
    pub runtime_observed_runs: i64,
    pub tool_calls: Option<f64>,
    pub tool_calls_observed_runs: i64,
    /// Mean human decisions attributable to the run's task.
    pub human_interventions: Option<f64>,
    /// Mean non-success outcomes per run, in `[0.0, 1.0]`.
    pub error_rate: Option<f64>,
    /// Mean seconds from recovery-execution creation to applied, averaged over
    /// runs that actually had a recovery. `None` when none did — a run that
    /// never needed recovery is not a zero-second recovery.
    pub rollback_or_recovery_seconds: Option<f64>,
    pub recovery_observed_runs: i64,
    /// Mean USD per run. `None` when no gateway rows exist for these runs —
    /// absence of billing evidence is unknown cost, never zero cost.
    pub estimated_cost_per_run: Option<f64>,
    pub cost_observed_runs: i64,
}

/// A treatment-vs-control comparison within one stratum.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StratumComparison {
    pub stratum: String,
    pub treatment: Option<ArmAggregate>,
    pub control: Option<ArmAggregate>,
    /// Populated only when both arms cleared [`MIN_RUNS_PER_ARM`].
    pub effect: Option<Vec<MetricEffect>>,
    pub withheld_reason: Option<String>,
}

/// A single metric's treatment-minus-control difference.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MetricEffect {
    pub metric: PilotMetric,
    pub contract_name: String,
    pub treatment_value: f64,
    pub control_value: f64,
    /// `treatment - control`. Negative means treatment used less of it.
    pub absolute_delta: f64,
    /// Relative change against control. `None` when control is 0.0, since a
    /// percentage against a zero baseline is undefined, not infinite.
    pub relative_delta: Option<f64>,
    pub provenance: ProvenanceClass,
}

/// Why a metric carries no value.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MetricGap {
    pub metric: PilotMetric,
    pub contract_name: String,
    pub reason: UnknownReason,
    pub detail: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PilotMetricsReport {
    pub contract_version: String,
    pub company_id: Uuid,
    pub window_starts_at: DateTime<Utc>,
    pub window_ends_at: DateTime<Utc>,
    pub as_of: DateTime<Utc>,
    pub strata: Vec<StratumComparison>,
    /// Runs in the window with no recorded arm (resumed, or predating the signal).
    pub unassigned_runs: i64,
    pub total_treatment_runs: i64,
    pub total_control_runs: i64,
    /// Operator-supplied baselines by stratum. Empty until a pilot supplies them.
    pub manual_baseline_minutes: Vec<(String, f64)>,
    pub gaps: Vec<MetricGap>,
    pub completeness: CompletenessGrade,
    /// True only if at least one stratum emitted an effect estimate.
    pub effect_estimated: bool,
}

impl PilotMetricsReport {
    /// Canonical digest over the report, for pinning a published claim to the
    /// evidence that produced it.
    pub fn digest(&self) -> String {
        let canonical =
            serde_json::to_vec(self).expect("pilot metrics report is serializable by construction");
        let mut hasher = Sha256::new();
        hasher.update(b"hsm.company_os.pilot_metrics.report.v1\0");
        hasher.update((canonical.len() as u64).to_be_bytes());
        hasher.update(canonical);
        format!("{:x}", hasher.finalize())
    }

    pub fn to_json(&self) -> Value {
        serde_json::to_value(self).expect("pilot metrics report is serializable by construction")
    }
}

#[derive(sqlx::FromRow)]
struct CellRow {
    arm: String,
    stratum: String,
    runs: i64,
    mean_runtime_ms: Option<f64>,
    runtime_observed_runs: i64,
    mean_tool_calls: Option<f64>,
    tool_calls_observed_runs: i64,
    mean_human_interventions: Option<f64>,
    mean_error_rate: Option<f64>,
    mean_recovery_seconds: Option<f64>,
    recovery_observed_runs: i64,
    mean_cost_usd: Option<f64>,
    cost_observed_runs: i64,
}

/// Collect the contract metrics for `company_id` over `[starts_at, ends_at)`.
///
/// Aggregation happens in SQL so the window is not materialised in memory, and
/// every metric carries its own observed-run count so a cell where only some
/// runs recorded a value is not silently averaged as if all had.
pub async fn collect_pilot_metrics(
    pool: &PgPool,
    company_id: Uuid,
    starts_at: DateTime<Utc>,
    ends_at: DateTime<Utc>,
) -> Result<PilotMetricsReport, sqlx::Error> {
    let cells = sqlx::query_as::<_, CellRow>(
        r#"
        WITH arm_runs AS (
            SELECT
                t.context_snapshot->'learned_evidence'->>'arm' AS arm,
                t.actor AS stratum,
                t.latency_ms,
                t.total_tool_calls,
                t.outcome,
                -- Neither company_approval_requests nor
                -- company_recovery_execution_outbox carry a run_id, so both are
                -- necessarily correlated on task_id below and resolve to one
                -- task-level number, not a per-run one. When a task has more
                -- than one run in the window (a retry or recovery), attribute
                -- that number to only its most recent run here so AVG() over
                -- the arm counts it once instead of once per sibling run,
                -- which would over-weight tasks with more retries.
                ROW_NUMBER() OVER (
                    PARTITION BY t.task_id ORDER BY t.created_at DESC, t.id DESC
                ) = 1 AS is_latest_task_run,
                -- Absence of gateway rows is unknown cost, not zero cost, so
                -- NULL is preserved here rather than collapsed with COALESCE.
                (SELECT SUM(g.cost_usd)::float8
                   FROM llm_gateway_events g
                  WHERE g.company_id = t.company_id
                    AND g.run_id = t.run_id) AS cost_usd,
                -- A run with no task cannot have approvals attributed to it.
                -- That is unknown, not zero, so it stays NULL and drops out of
                -- the average instead of dragging it toward zero.
                CASE WHEN t.task_id IS NULL THEN NULL ELSE (
                    SELECT COUNT(*)
                      FROM company_approval_requests a
                     WHERE a.company_id = t.company_id
                       AND a.subject_type = 'task'
                       AND a.subject_id = t.task_id::text
                       AND a.decided_by IS NOT NULL
                       AND a.decided_at IS NOT NULL
                       AND a.decided_at < $3)::float8
                END AS human_interventions,
                -- Recovery duration for this run's task. NULL when no recovery
                -- ran: never needing recovery is not a zero-second recovery, and
                -- averaging it as zero would understate the arm's real cost.
                (SELECT AVG(EXTRACT(EPOCH FROM (rec.applied_at - rec.created_at)))::float8
                   FROM company_recovery_execution_outbox rec
                  WHERE rec.company_id = t.company_id
                    AND rec.failed_task_id = t.task_id
                    AND rec.applied_at IS NOT NULL
                    AND rec.applied_at < $3) AS recovery_seconds
            FROM agent_run_traces t
            WHERE t.company_id = $1
              AND t.created_at >= $2
              AND t.created_at < $3
              AND t.run_id IS NOT NULL
              AND t.outcome <> 'settlement_pending'
              AND t.trace_complete
              AND t.context_snapshot->'learned_evidence'->>'arm' IN ('treatment','control')
        )
        SELECT
            arm,
            stratum,
            COUNT(*)::bigint AS runs,
            AVG(latency_ms::float8) AS mean_runtime_ms,
            COUNT(latency_ms)::bigint AS runtime_observed_runs,
            AVG(total_tool_calls::float8) AS mean_tool_calls,
            COUNT(total_tool_calls)::bigint AS tool_calls_observed_runs,
            AVG(CASE WHEN is_latest_task_run THEN human_interventions ELSE NULL END)
                AS mean_human_interventions,
            AVG(CASE WHEN outcome <> 'success' THEN 1.0::float8 ELSE 0.0::float8 END)
                AS mean_error_rate,
            AVG(CASE WHEN is_latest_task_run THEN recovery_seconds ELSE NULL END)
                AS mean_recovery_seconds,
            COUNT(CASE WHEN is_latest_task_run THEN recovery_seconds ELSE NULL END)::bigint
                AS recovery_observed_runs,
            AVG(cost_usd) AS mean_cost_usd,
            COUNT(cost_usd)::bigint AS cost_observed_runs
        FROM arm_runs
        GROUP BY arm, stratum
        ORDER BY stratum, arm
        "#,
    )
    .bind(company_id)
    .bind(starts_at)
    .bind(ends_at)
    .fetch_all(pool)
    .await?;

    // Every trace in the window that the comparison could not use, so the report
    // accounts for the whole population. The `run_id IS NULL` arm mirrors the
    // filter above: without it, an armed trace with no run would vanish from
    // both the cells and this count.
    let unassigned_runs: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*)::bigint FROM agent_run_traces t
           WHERE t.company_id = $1
             AND t.created_at >= $2
             AND t.created_at < $3
             AND t.outcome <> 'settlement_pending'
             AND t.trace_complete
             AND (
                 t.run_id IS NULL
                 OR COALESCE(t.context_snapshot->'learned_evidence'->>'arm', '')
                    NOT IN ('treatment','control')
             )"#,
    )
    .bind(company_id)
    .bind(starts_at)
    .bind(ends_at)
    .fetch_one(pool)
    .await?;

    let manual_baselines: Vec<(String, f64)> = sqlx::query_as(
        r#"SELECT stratum, manual_baseline_minutes::float8
             FROM company_pilot_manual_baselines
            WHERE company_id = $1 AND superseded_at IS NULL
            ORDER BY stratum"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;

    let as_of: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(pool)
        .await?;

    Ok(build_report(
        company_id,
        starts_at,
        ends_at,
        as_of,
        cells,
        unassigned_runs,
        manual_baselines,
    ))
}

fn to_aggregate(row: &CellRow) -> ArmAggregate {
    ArmAggregate {
        arm: row.arm.clone(),
        stratum: row.stratum.clone(),
        runs: row.runs,
        agent_runtime_minutes: row.mean_runtime_ms.map(|ms| ms / 60_000.0),
        runtime_observed_runs: row.runtime_observed_runs,
        tool_calls: row.mean_tool_calls,
        tool_calls_observed_runs: row.tool_calls_observed_runs,
        human_interventions: row.mean_human_interventions,
        error_rate: row.mean_error_rate,
        rollback_or_recovery_seconds: row.mean_recovery_seconds,
        recovery_observed_runs: row.recovery_observed_runs,
        estimated_cost_per_run: row.mean_cost_usd,
        cost_observed_runs: row.cost_observed_runs,
    }
}

/// Pure assembly of the report from collected cells. Split out from the query so
/// the honesty gates are testable without a database.
fn build_report(
    company_id: Uuid,
    starts_at: DateTime<Utc>,
    ends_at: DateTime<Utc>,
    as_of: DateTime<Utc>,
    cells: Vec<CellRow>,
    unassigned_runs: i64,
    manual_baseline_minutes: Vec<(String, f64)>,
) -> PilotMetricsReport {
    let mut strata_keys: Vec<String> = cells.iter().map(|c| c.stratum.clone()).collect();
    strata_keys.sort();
    strata_keys.dedup();

    let mut strata = Vec::new();
    let mut total_treatment_runs = 0i64;
    let mut total_control_runs = 0i64;
    let mut effect_estimated = false;

    for stratum in strata_keys {
        let treatment = cells
            .iter()
            .find(|c| c.stratum == stratum && c.arm == "treatment")
            .map(to_aggregate);
        let control = cells
            .iter()
            .find(|c| c.stratum == stratum && c.arm == "control")
            .map(to_aggregate);

        total_treatment_runs += treatment.as_ref().map(|a| a.runs).unwrap_or(0);
        total_control_runs += control.as_ref().map(|a| a.runs).unwrap_or(0);

        let (effect, withheld_reason) = match (&treatment, &control) {
            (Some(t), Some(c)) if t.runs >= MIN_RUNS_PER_ARM && c.runs >= MIN_RUNS_PER_ARM => {
                let effects = compare_arms(t, c);
                if effects.is_empty() {
                    (
                        None,
                        Some(
                            "both arms are populated but no metric was observed in both"
                                .to_string(),
                        ),
                    )
                } else {
                    effect_estimated = true;
                    (Some(effects), None)
                }
            }
            (Some(t), Some(c)) => (
                None,
                Some(format!(
                    "insufficient sample: treatment={} control={} (need {} per arm)",
                    t.runs, c.runs, MIN_RUNS_PER_ARM
                )),
            ),
            (Some(_), None) => (
                None,
                Some("no control arm in this stratum; a single arm cannot show an effect".into()),
            ),
            (None, Some(_)) => (
                None,
                Some("no treatment arm in this stratum; a single arm cannot show an effect".into()),
            ),
            (None, None) => (None, Some("no runs in this stratum".into())),
        };

        strata.push(StratumComparison {
            stratum,
            treatment,
            control,
            effect,
            withheld_reason,
        });
    }

    let gaps = collect_gaps(&cells, &manual_baseline_minutes);
    let completeness = grade(&strata, &gaps, effect_estimated);

    PilotMetricsReport {
        contract_version: PILOT_CONTRACT_VERSION.to_string(),
        company_id,
        window_starts_at: starts_at,
        window_ends_at: ends_at,
        as_of,
        strata,
        unassigned_runs,
        total_treatment_runs,
        total_control_runs,
        manual_baseline_minutes,
        gaps,
        completeness,
        effect_estimated,
    }
}

/// Difference per metric, skipping any metric not observed in *both* arms.
fn compare_arms(treatment: &ArmAggregate, control: &ArmAggregate) -> Vec<MetricEffect> {
    let mut out = Vec::new();
    let pairs: [(PilotMetric, Option<f64>, Option<f64>); 5] = [
        (
            PilotMetric::RollbackOrRecoveryTime,
            treatment.rollback_or_recovery_seconds,
            control.rollback_or_recovery_seconds,
        ),
        (
            PilotMetric::AgentRuntimeMinutes,
            treatment.agent_runtime_minutes,
            control.agent_runtime_minutes,
        ),
        (
            PilotMetric::ToolCalls,
            treatment.tool_calls,
            control.tool_calls,
        ),
        (
            PilotMetric::ErrorCountBeforeAfter,
            treatment.error_rate,
            control.error_rate,
        ),
        (
            PilotMetric::EstimatedCostPerRun,
            treatment.estimated_cost_per_run,
            control.estimated_cost_per_run,
        ),
    ];

    for (metric, t_value, c_value) in pairs {
        let (Some(t_value), Some(c_value)) = (t_value, c_value) else {
            continue;
        };
        out.push(MetricEffect {
            metric,
            contract_name: metric.contract_name().to_string(),
            treatment_value: t_value,
            control_value: c_value,
            absolute_delta: t_value - c_value,
            // A percentage against a zero baseline is undefined. Reporting it as
            // infinity or as 100% would both be claims the data cannot support.
            relative_delta: if c_value == 0.0 {
                None
            } else {
                Some((t_value - c_value) / c_value)
            },
            provenance: metric.provenance(),
        });
    }

    // human_interventions is Derived, so it is reported alongside the observed
    // metrics but only when both arms actually have a value.
    if let (Some(t_value), Some(c_value)) =
        (treatment.human_interventions, control.human_interventions)
    {
        out.push(MetricEffect {
            metric: PilotMetric::HumanInterventions,
            contract_name: PilotMetric::HumanInterventions.contract_name().to_string(),
            treatment_value: t_value,
            control_value: c_value,
            absolute_delta: t_value - c_value,
            relative_delta: if c_value == 0.0 {
                None
            } else {
                Some((t_value - c_value) / c_value)
            },
            provenance: PilotMetric::HumanInterventions.provenance(),
        });
    }

    out
}

/// Name every contract metric this window could not fully support.
fn collect_gaps(cells: &[CellRow], manual_baselines: &[(String, f64)]) -> Vec<MetricGap> {
    let mut gaps = Vec::new();

    if manual_baselines.is_empty() {
        gaps.push(MetricGap {
            metric: PilotMetric::ManualBaselineMinutes,
            contract_name: PilotMetric::ManualBaselineMinutes
                .contract_name()
                .to_string(),
            reason: UnknownReason::NotObserved,
            detail: "no operator-supplied baseline recorded; agent-vs-human savings cannot be \
                     computed from run ledgers alone"
                .to_string(),
        });
    }

    if cells.iter().all(|c| c.cost_observed_runs == 0) {
        gaps.push(MetricGap {
            metric: PilotMetric::EstimatedCostPerRun,
            contract_name: PilotMetric::EstimatedCostPerRun.contract_name().to_string(),
            reason: UnknownReason::NotObserved,
            detail: "no llm_gateway_events rows joined to these runs; cost is unknown, not zero"
                .to_string(),
        });
    }

    if cells.iter().all(|c| c.runtime_observed_runs == 0) {
        gaps.push(MetricGap {
            metric: PilotMetric::AgentRuntimeMinutes,
            contract_name: PilotMetric::AgentRuntimeMinutes.contract_name().to_string(),
            reason: UnknownReason::NotObserved,
            detail: "no run in the window recorded latency_ms".to_string(),
        });
    }

    if cells.iter().all(|c| c.tool_calls_observed_runs == 0) {
        gaps.push(MetricGap {
            metric: PilotMetric::ToolCalls,
            contract_name: PilotMetric::ToolCalls.contract_name().to_string(),
            reason: UnknownReason::NotObserved,
            detail: "no run in the window recorded total_tool_calls".to_string(),
        });
    }

    // No recovery in the window is the healthy case, not a measurement failure —
    // but it still means the metric carries no value, so it is named rather than
    // passed over in silence.
    if cells.iter().all(|c| c.recovery_observed_runs == 0) {
        gaps.push(MetricGap {
            metric: PilotMetric::RollbackOrRecoveryTime,
            contract_name: PilotMetric::RollbackOrRecoveryTime
                .contract_name()
                .to_string(),
            reason: UnknownReason::NotObserved,
            detail: "no completed recovery executions joined to these runs; \
                     recoveries outside company_recovery_execution_outbox are not counted"
                .to_string(),
        });
    }

    // hitl_override_events carries no run or task linkage, so overrides that
    // happened outside an approval request are structurally invisible here.
    if cells.iter().all(|c| c.mean_human_interventions.is_none()) {
        gaps.push(MetricGap {
            metric: PilotMetric::HumanInterventions,
            contract_name: PilotMetric::HumanInterventions.contract_name().to_string(),
            reason: UnknownReason::NotObserved,
            detail: "no task-scoped approval decisions joined to these runs; \
                     hitl_override_events are not run-attributable and are excluded"
                .to_string(),
        });
    }

    gaps
}

fn grade(
    strata: &[StratumComparison],
    gaps: &[MetricGap],
    effect_estimated: bool,
) -> CompletenessGrade {
    if strata.is_empty() {
        return CompletenessGrade::Insufficient;
    }
    if !effect_estimated {
        // Arms exist but nothing cleared the gates: usable as description of the
        // window, never as evidence of an effect.
        return CompletenessGrade::Insufficient;
    }
    if gaps.is_empty() {
        return CompletenessGrade::CompleteObserved;
    }
    // Two metrics can be legitimately absent without the window being deficient:
    // operator testimony that nobody has supplied yet, and a recovery time for a
    // window in which nothing needed recovering. An absence of failures is a
    // healthy result, and grading it `Partial` would penalise the good case.
    let structurally_optional = |metric: &PilotMetric| {
        matches!(
            metric,
            PilotMetric::ManualBaselineMinutes | PilotMetric::RollbackOrRecoveryTime
        )
    };
    if gaps.iter().all(|gap| structurally_optional(&gap.metric)) {
        CompletenessGrade::CompleteWithAssumptions
    } else {
        CompletenessGrade::Partial
    }
}

/// Persist a report as pinned evidence. Returns the snapshot id.
///
/// The digest is computed here rather than accepted from the caller, so a stored
/// snapshot always hashes the bytes it actually contains.
pub async fn persist_snapshot(
    pool: &PgPool,
    report: &PilotMetricsReport,
    built_by: &str,
) -> Result<Uuid, sqlx::Error> {
    let grade = serde_json::to_value(&report.completeness)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_else(|| "insufficient".to_string());

    sqlx::query_scalar(
        r#"INSERT INTO company_pilot_metric_snapshots
           (company_id, contract_version, window_starts_at, window_ends_at, as_of,
            report, report_digest, completeness_grade, effect_estimated, built_by, occurred_at)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$5)
           RETURNING id"#,
    )
    .bind(report.company_id)
    .bind(&report.contract_version)
    .bind(report.window_starts_at)
    .bind(report.window_ends_at)
    .bind(report.as_of)
    .bind(sqlx::types::Json(report.to_json()))
    .bind(report.digest())
    .bind(grade)
    .bind(report.effect_estimated)
    .bind(built_by)
    .fetch_one(pool)
    .await
}

/// Human-readable summary. Leads with the refusal when there is no effect to
/// report, so a reader cannot skim past a withheld estimate.
pub fn summarize(report: &PilotMetricsReport) -> Value {
    let mut lines = Vec::new();
    for stratum in &report.strata {
        if let Some(reason) = &stratum.withheld_reason {
            lines.push(json!({
                "stratum": stratum.stratum,
                "effect": Value::Null,
                "withheld_reason": reason,
            }));
        } else if let Some(effects) = &stratum.effect {
            lines.push(json!({
                "stratum": stratum.stratum,
                "effect": effects
                    .iter()
                    .map(|e| json!({
                        "metric": e.contract_name,
                        "treatment": e.treatment_value,
                        "control": e.control_value,
                        "absolute_delta": e.absolute_delta,
                        "relative_delta": e.relative_delta,
                        "provenance": &e.provenance,
                    }))
                    .collect::<Vec<_>>(),
            }));
        }
    }
    json!({
        "contract_version": report.contract_version,
        "completeness": &report.completeness,
        "effect_estimated": report.effect_estimated,
        "treatment_runs": report.total_treatment_runs,
        "control_runs": report.total_control_runs,
        "unassigned_runs": report.unassigned_runs,
        "gaps": report.gaps.iter().map(|g| json!({
            "metric": g.contract_name,
            "reason": &g.reason,
            "detail": g.detail,
        })).collect::<Vec<_>>(),
        "strata": lines,
        "digest": report.digest(),
    })
}

#[cfg(test)]
mod tests;
