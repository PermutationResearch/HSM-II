use super::*;
use crate::company_os::production_readiness::production_readiness_contract;
use chrono::Duration;

fn cell(arm: &str, stratum: &str, runs: i64) -> CellRow {
    CellRow {
        arm: arm.to_string(),
        stratum: stratum.to_string(),
        runs,
        mean_runtime_ms: Some(60_000.0),
        runtime_observed_runs: runs,
        mean_tool_calls: Some(4.0),
        tool_calls_observed_runs: runs,
        mean_human_interventions: Some(0.5),
        mean_error_rate: Some(0.25),
        mean_recovery_seconds: Some(30.0),
        recovery_observed_runs: runs,
        mean_cost_usd: Some(0.10),
        cost_observed_runs: runs,
    }
}

fn window() -> (DateTime<Utc>, DateTime<Utc>, DateTime<Utc>) {
    let ends = DateTime::parse_from_rfc3339("2026-08-05T00:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    (ends - Duration::days(7), ends, ends)
}

fn report_from(cells: Vec<CellRow>, baselines: Vec<(String, f64)>) -> PilotMetricsReport {
    let (starts, ends, as_of) = window();
    build_report(Uuid::nil(), starts, ends, as_of, cells, 0, baselines)
}

/// The linchpin: the collector and the contract must name the same six metrics.
///
/// Without this, a metric can be renamed on either side and the contract silently
/// goes back to being a list of strings nothing collects.
#[test]
fn collector_covers_exactly_the_contract_metrics() {
    let contract = production_readiness_contract();
    let contract_names: std::collections::BTreeSet<&str> = contract
        .customer_evidence
        .metrics_to_capture
        .iter()
        .copied()
        .collect();
    let collector_names: std::collections::BTreeSet<&str> = PilotMetric::ALL
        .iter()
        .map(|metric| metric.contract_name())
        .collect();

    assert_eq!(
        contract_names, collector_names,
        "production_readiness metrics_to_capture and PilotMetric::ALL have drifted"
    );
}

#[test]
fn every_contract_metric_declares_its_provenance() {
    // manual_baseline_minutes is testimony; it must never claim to be observed.
    assert_eq!(
        PilotMetric::ManualBaselineMinutes.provenance(),
        ProvenanceClass::OperatorSupplied
    );
    // Approvals join through a text subject_id, so the count is reconstructed.
    assert_eq!(
        PilotMetric::HumanInterventions.provenance(),
        ProvenanceClass::Derived
    );
    for metric in [
        PilotMetric::AgentRuntimeMinutes,
        PilotMetric::ToolCalls,
        PilotMetric::ErrorCountBeforeAfter,
        PilotMetric::EstimatedCostPerRun,
    ] {
        assert_eq!(metric.provenance(), ProvenanceClass::Observed);
    }
}

#[test]
fn underpowered_arms_withhold_the_effect_estimate() {
    let report = report_from(
        vec![
            cell("treatment", "worker", MIN_RUNS_PER_ARM - 1),
            cell("control", "worker", MIN_RUNS_PER_ARM),
        ],
        vec![],
    );

    assert!(!report.effect_estimated);
    let stratum = &report.strata[0];
    assert!(stratum.effect.is_none());
    assert!(
        stratum
            .withheld_reason
            .as_ref()
            .expect("underpowered comparison must state why it was withheld")
            .contains("insufficient sample")
    );
    assert_eq!(report.completeness, CompletenessGrade::Insufficient);
}

#[test]
fn a_single_arm_never_produces_an_effect() {
    let report = report_from(
        vec![cell("treatment", "worker", MIN_RUNS_PER_ARM * 5)],
        vec![],
    );

    assert!(!report.effect_estimated);
    assert_eq!(report.completeness, CompletenessGrade::Insufficient);
    assert!(
        report.strata[0]
            .withheld_reason
            .as_ref()
            .expect("single-arm stratum must state why")
            .contains("no control arm")
    );
}

#[test]
fn both_arms_populated_produce_a_signed_delta() {
    let mut treatment = cell("treatment", "worker", MIN_RUNS_PER_ARM);
    treatment.mean_tool_calls = Some(3.0);
    let mut control = cell("control", "worker", MIN_RUNS_PER_ARM);
    control.mean_tool_calls = Some(6.0);

    let report = report_from(vec![treatment, control], vec![]);
    assert!(report.effect_estimated);

    let effects = report.strata[0]
        .effect
        .as_ref()
        .expect("populated arms should produce effects");
    let tool_calls = effects
        .iter()
        .find(|e| e.metric == PilotMetric::ToolCalls)
        .expect("tool_calls observed in both arms");

    assert_eq!(tool_calls.absolute_delta, -3.0);
    assert_eq!(tool_calls.relative_delta, Some(-0.5));
}

/// A percentage against a zero baseline is undefined, not infinite or 100%.
#[test]
fn zero_control_baseline_yields_no_relative_delta() {
    let mut treatment = cell("treatment", "worker", MIN_RUNS_PER_ARM);
    treatment.mean_error_rate = Some(0.2);
    let mut control = cell("control", "worker", MIN_RUNS_PER_ARM);
    control.mean_error_rate = Some(0.0);

    let report = report_from(vec![treatment, control], vec![]);
    let effect = report.strata[0]
        .effect
        .as_ref()
        .unwrap()
        .iter()
        .find(|e| e.metric == PilotMetric::ErrorCountBeforeAfter)
        .expect("error rate observed in both arms");

    assert_eq!(effect.absolute_delta, 0.2);
    assert_eq!(effect.relative_delta, None);
}

/// Unobserved cost must not be compared as if it were zero.
#[test]
fn unobserved_cost_is_skipped_and_reported_as_a_gap() {
    let mut treatment = cell("treatment", "worker", MIN_RUNS_PER_ARM);
    treatment.mean_cost_usd = None;
    treatment.cost_observed_runs = 0;
    let mut control = cell("control", "worker", MIN_RUNS_PER_ARM);
    control.mean_cost_usd = None;
    control.cost_observed_runs = 0;

    let report = report_from(vec![treatment, control], vec![]);

    let effects = report.strata[0].effect.as_ref().unwrap();
    assert!(
        !effects
            .iter()
            .any(|e| e.metric == PilotMetric::EstimatedCostPerRun),
        "cost must not be compared when neither arm observed it"
    );
    let gap = report
        .gaps
        .iter()
        .find(|g| g.metric == PilotMetric::EstimatedCostPerRun)
        .expect("missing cost must be reported as a gap");
    assert!(gap.detail.contains("not zero"));
}

/// A healthy window — nothing needed recovering — must not be graded as
/// deficient just because the recovery metric has no value to report.
#[test]
fn no_recovery_in_the_window_still_grades_complete_with_assumptions() {
    let mut treatment = cell("treatment", "worker", MIN_RUNS_PER_ARM);
    treatment.mean_recovery_seconds = None;
    treatment.recovery_observed_runs = 0;
    let mut control = cell("control", "worker", MIN_RUNS_PER_ARM);
    control.mean_recovery_seconds = None;
    control.recovery_observed_runs = 0;

    let report = report_from(vec![treatment, control], vec![("worker".into(), 45.0)]);

    assert_eq!(report.gaps.len(), 1);
    assert_eq!(report.gaps[0].metric, PilotMetric::RollbackOrRecoveryTime);
    assert_eq!(
        report.completeness,
        CompletenessGrade::CompleteWithAssumptions
    );
}

/// A window with every observable metric but no operator testimony is the
/// expected steady state, and must not be graded as if data were missing.
#[test]
fn missing_only_the_operator_baseline_grades_complete_with_assumptions() {
    let report = report_from(
        vec![
            cell("treatment", "worker", MIN_RUNS_PER_ARM),
            cell("control", "worker", MIN_RUNS_PER_ARM),
        ],
        vec![],
    );

    assert_eq!(report.gaps.len(), 1);
    assert_eq!(report.gaps[0].metric, PilotMetric::ManualBaselineMinutes);
    assert_eq!(
        report.completeness,
        CompletenessGrade::CompleteWithAssumptions
    );
}

#[test]
fn operator_baseline_present_grades_complete_observed() {
    let report = report_from(
        vec![
            cell("treatment", "worker", MIN_RUNS_PER_ARM),
            cell("control", "worker", MIN_RUNS_PER_ARM),
        ],
        vec![("worker".to_string(), 45.0)],
    );

    assert!(report.gaps.is_empty());
    assert_eq!(report.completeness, CompletenessGrade::CompleteObserved);
}

#[test]
fn digest_changes_when_any_reported_number_changes() {
    let base = report_from(
        vec![
            cell("treatment", "worker", MIN_RUNS_PER_ARM),
            cell("control", "worker", MIN_RUNS_PER_ARM),
        ],
        vec![],
    );
    let mut altered_cell = cell("treatment", "worker", MIN_RUNS_PER_ARM);
    altered_cell.mean_tool_calls = Some(4.5);
    let altered = report_from(
        vec![altered_cell, cell("control", "worker", MIN_RUNS_PER_ARM)],
        vec![],
    );

    assert_ne!(base.digest(), altered.digest());
    assert_eq!(base.digest(), base.digest(), "digest must be deterministic");
}

#[test]
fn summary_leads_with_the_refusal_when_no_effect_was_estimated() {
    let report = report_from(
        vec![cell("treatment", "worker", MIN_RUNS_PER_ARM * 3)],
        vec![],
    );
    let summary = summarize(&report);

    assert_eq!(summary["effect_estimated"], serde_json::json!(false));
    assert_eq!(summary["completeness"], serde_json::json!("insufficient"));
    assert!(summary["strata"][0]["withheld_reason"].is_string());
    assert!(summary["strata"][0]["effect"].is_null());
}

// ── Arm assignment ────────────────────────────────────────────────────────────

use crate::company_os::self_improvement::LearnedEvidenceInjection;

#[test]
fn injection_disabled_is_control() {
    let injection = LearnedEvidenceInjection {
        enabled: false,
        limit: 8,
        skill_ids: vec![],
        proposal_ids: vec![],
    };
    assert_eq!(injection.arm(), "control");
}

/// Enabled but nothing rendered produces a prompt byte-identical to the disabled
/// case. Counting it as treated would dilute the measured effect toward zero.
#[test]
fn injection_enabled_with_no_rows_is_control_not_treatment() {
    let injection = LearnedEvidenceInjection {
        enabled: true,
        limit: 8,
        skill_ids: vec![],
        proposal_ids: vec![],
    };
    assert_eq!(injection.arm(), "control");
}

// ── Collector against a live schema ───────────────────────────────────────────

use sqlx::PgPool;

async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
        .bind(slug)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Insert one trace carrying an explicit arm, plus its task and run.
async fn seed_trace(
    pool: &PgPool,
    company_id: Uuid,
    arm: Option<&str>,
    actor: &str,
    outcome: &str,
    tool_calls: i16,
    latency_ms: i32,
    cost_usd: Option<f64>,
    _seq: i32,
) -> Uuid {
    // `display_number` has two constraints the caller's loop index cannot
    // satisfy: the task-context snapshot validator requires it to be strictly
    // positive (the loop starts at 0), and `idx_tasks_company_display_number`
    // makes it unique per company (each iteration seeds a treatment *and* a
    // control trace with the same index). Allocate the next free number per
    // company here so the fixture can neither start at zero nor collide with
    // itself.
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,display_number)
         VALUES($1,'t',(SELECT COALESCE(MAX(display_number),0)+1 FROM tasks WHERE company_id=$1))
         RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,status) VALUES($1,$2,'running') RETURNING id",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(pool)
    .await
    .unwrap();

    let snapshot = match arm {
        Some(arm) => serde_json::json!({"has_goals": true, "learned_evidence": {"arm": arm}}),
        // Mirrors a resumed run: context recorded, but no arm observed.
        None => serde_json::json!({"has_goals": true}),
    };
    let trace_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_run_traces
           (company_id,run_id,task_id,actor,prompt_hash,context_snapshot,outcome,
            total_tool_calls,latency_ms,trace_complete)
           VALUES($1,$2,$3,$4,'hash',$5,$6,$7,$8,true) RETURNING id"#,
    )
    .bind(company_id)
    .bind(run_id)
    .bind(task_id)
    .bind(actor)
    .bind(sqlx::types::Json(snapshot))
    .bind(outcome)
    .bind(tool_calls)
    .bind(latency_ms)
    .fetch_one(pool)
    .await
    .unwrap();

    if let Some(cost) = cost_usd {
        sqlx::query(
            r#"INSERT INTO llm_gateway_events
               (company_id,run_id,model,prompt_tokens,completion_tokens,total_tokens,cost_usd)
               VALUES($1,$2,'test-model',10,10,20,$3)"#,
        )
        .bind(company_id)
        .bind(run_id)
        .bind(cost)
        .execute(pool)
        .await
        .unwrap();
    }
    trace_id
}

fn live_window() -> (DateTime<Utc>, DateTime<Utc>) {
    let now = Utc::now();
    (now - Duration::days(1), now + Duration::hours(1))
}

#[sqlx::test(migrations = "./migrations")]
async fn collects_both_arms_and_computes_an_effect(pool: PgPool) {
    let company_id = seed_company(&pool, "pilot-both-arms").await;
    for seq in 0..MIN_RUNS_PER_ARM as i32 {
        // Treatment: fewer tool calls, cheaper.
        seed_trace(
            &pool,
            company_id,
            Some("treatment"),
            "worker",
            "success",
            3,
            60_000,
            Some(0.05),
            seq,
        )
        .await;
        seed_trace(
            &pool,
            company_id,
            Some("control"),
            "worker",
            "success",
            6,
            120_000,
            Some(0.10),
            seq + 1000,
        )
        .await;
    }

    let (starts, ends) = live_window();
    let report = collect_pilot_metrics(&pool, company_id, starts, ends)
        .await
        .unwrap();

    assert_eq!(report.total_treatment_runs, MIN_RUNS_PER_ARM);
    assert_eq!(report.total_control_runs, MIN_RUNS_PER_ARM);
    assert!(report.effect_estimated);

    let effects = report.strata[0]
        .effect
        .as_ref()
        .expect("both arms cleared the floor");
    let tool_calls = effects
        .iter()
        .find(|e| e.metric == PilotMetric::ToolCalls)
        .expect("tool_calls compared");
    assert_eq!(tool_calls.treatment_value, 3.0);
    assert_eq!(tool_calls.control_value, 6.0);
    assert_eq!(tool_calls.relative_delta, Some(-0.5));

    let runtime = effects
        .iter()
        .find(|e| e.metric == PilotMetric::AgentRuntimeMinutes)
        .expect("runtime compared");
    assert_eq!(runtime.treatment_value, 1.0, "60s should read as 1 minute");
    assert_eq!(runtime.control_value, 2.0);

    let cost = effects
        .iter()
        .find(|e| e.metric == PilotMetric::EstimatedCostPerRun)
        .expect("cost compared");
    assert!((cost.treatment_value - 0.05).abs() < 1e-9);
}

#[sqlx::test(migrations = "./migrations")]
async fn runs_without_an_arm_are_excluded_and_counted(pool: PgPool) {
    let company_id = seed_company(&pool, "pilot-unassigned").await;
    for seq in 0..3 {
        seed_trace(
            &pool, company_id, None, "worker", "success", 5, 1000, None, seq,
        )
        .await;
    }

    let (starts, ends) = live_window();
    let report = collect_pilot_metrics(&pool, company_id, starts, ends)
        .await
        .unwrap();

    assert_eq!(report.unassigned_runs, 3);
    assert_eq!(report.total_treatment_runs, 0);
    assert_eq!(report.total_control_runs, 0);
    assert!(!report.effect_estimated);
    assert_eq!(report.completeness, CompletenessGrade::Insufficient);
}

/// Runs with no gateway rows must leave cost unknown. Averaging them in as $0
/// would manufacture a cost saving out of missing billing data.
#[sqlx::test(migrations = "./migrations")]
async fn absent_gateway_rows_leave_cost_unknown_not_zero(pool: PgPool) {
    let company_id = seed_company(&pool, "pilot-no-cost").await;
    for seq in 0..MIN_RUNS_PER_ARM as i32 {
        seed_trace(
            &pool,
            company_id,
            Some("treatment"),
            "worker",
            "success",
            3,
            1000,
            None,
            seq,
        )
        .await;
        seed_trace(
            &pool,
            company_id,
            Some("control"),
            "worker",
            "success",
            4,
            1000,
            None,
            seq + 1000,
        )
        .await;
    }

    let (starts, ends) = live_window();
    let report = collect_pilot_metrics(&pool, company_id, starts, ends)
        .await
        .unwrap();

    let treatment = report.strata[0].treatment.as_ref().unwrap();
    assert_eq!(treatment.cost_observed_runs, 0);
    assert_eq!(treatment.estimated_cost_per_run, None);
    assert!(
        !report.strata[0]
            .effect
            .as_ref()
            .unwrap()
            .iter()
            .any(|e| e.metric == PilotMetric::EstimatedCostPerRun),
        "cost must not appear as an effect when it was never observed"
    );
    assert!(
        report
            .gaps
            .iter()
            .any(|g| g.metric == PilotMetric::EstimatedCostPerRun)
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn snapshot_persists_with_a_digest_matching_its_report(pool: PgPool) {
    let company_id = seed_company(&pool, "pilot-snapshot").await;
    for seq in 0..MIN_RUNS_PER_ARM as i32 {
        seed_trace(
            &pool,
            company_id,
            Some("treatment"),
            "worker",
            "success",
            3,
            1000,
            Some(0.01),
            seq,
        )
        .await;
        seed_trace(
            &pool,
            company_id,
            Some("control"),
            "worker",
            "success",
            4,
            1000,
            Some(0.02),
            seq + 1000,
        )
        .await;
    }

    let (starts, ends) = live_window();
    let report = collect_pilot_metrics(&pool, company_id, starts, ends)
        .await
        .unwrap();
    let snapshot_id = persist_snapshot(&pool, &report, "pilot-test")
        .await
        .unwrap();

    let (stored_digest, stored_effect): (String, bool) = sqlx::query_as(
        "SELECT report_digest, effect_estimated FROM company_pilot_metric_snapshots WHERE id=$1",
    )
    .bind(snapshot_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    assert_eq!(stored_digest, report.digest());
    assert_eq!(stored_effect, report.effect_estimated);
}

/// The database, not just the collector, refuses a claim of effect on an
/// insufficient report.
#[sqlx::test(migrations = "./migrations")]
async fn database_rejects_an_effect_claim_on_an_insufficient_report(pool: PgPool) {
    let company_id = seed_company(&pool, "pilot-constraint").await;
    let now = Utc::now();
    let result = sqlx::query(
        r#"INSERT INTO company_pilot_metric_snapshots
           (company_id, contract_version, window_starts_at, window_ends_at, as_of,
            report, report_digest, completeness_grade, effect_estimated, built_by, occurred_at)
           VALUES($1,'v',$2,$3,$3,'{}'::jsonb,
                  'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',
                  'insufficient', true, 'test', $3)"#,
    )
    .bind(company_id)
    .bind(now - Duration::days(1))
    .bind(now)
    .execute(&pool)
    .await;

    let error = result.expect_err("insufficient reports may not claim an effect");
    assert!(
        error
            .to_string()
            .contains("pilot_snapshot_insufficient_has_no_effect_chk"),
        "unexpected error: {error}"
    );
}

/// An operator baseline is testimony and must be attributable to a supplier.
#[sqlx::test(migrations = "./migrations")]
async fn manual_baseline_feeds_the_report_and_requires_attribution(pool: PgPool) {
    let company_id = seed_company(&pool, "pilot-baseline").await;
    let now = Utc::now();

    sqlx::query(
        r#"INSERT INTO company_pilot_manual_baselines
           (company_id,stratum,manual_baseline_minutes,measurement_note,supplied_by,occurred_at)
           VALUES($1,'worker',45.0,'timed three tickets by hand','ops-lead',$2)"#,
    )
    .bind(company_id)
    .bind(now)
    .execute(&pool)
    .await
    .unwrap();

    let blank_supplier = sqlx::query(
        r#"INSERT INTO company_pilot_manual_baselines
           (company_id,stratum,manual_baseline_minutes,measurement_note,supplied_by,occurred_at)
           VALUES($1,'other',10.0,'note','   ',$2)"#,
    )
    .bind(company_id)
    .bind(now)
    .execute(&pool)
    .await;
    assert!(
        blank_supplier.is_err(),
        "an unattributed baseline must be rejected"
    );

    let (starts, ends) = live_window();
    let report = collect_pilot_metrics(&pool, company_id, starts, ends)
        .await
        .unwrap();

    assert_eq!(
        report.manual_baseline_minutes,
        vec![("worker".to_string(), 45.0)]
    );
    assert!(
        !report
            .gaps
            .iter()
            .any(|g| g.metric == PilotMetric::ManualBaselineMinutes),
        "a supplied baseline should clear the baseline gap"
    );
}

#[test]
fn injection_with_rendered_rows_is_treatment() {
    let injection = LearnedEvidenceInjection {
        enabled: true,
        limit: 8,
        skill_ids: vec![Uuid::new_v4()],
        proposal_ids: vec![Uuid::new_v4()],
    };
    assert_eq!(injection.arm(), "treatment");

    let snapshot = injection.to_snapshot_json();
    assert_eq!(snapshot["arm"], serde_json::json!("treatment"));
    assert_eq!(snapshot["injected_count"], serde_json::json!(1));
}
