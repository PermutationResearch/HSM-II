use super::*;
use chrono::TimeZone;
use sqlx::PgPool;

pub(super) fn observation() -> ResilienceObservation {
    ResilienceObservation {
        policy: Some(PolicyCapacityRow {
            autonomy_enabled: true,
            kill_switch: false,
            max_concurrent_runs: 3,
            daily_budget_usd: Some(100.0),
            occupied_task_slots: 1,
            spend_today_usd: 25.0,
        }),
        work: WorkPressureRow {
            open_tasks: 4,
            blocked_tasks: 0,
            dependency_blocked_tasks: 0,
            human_review_backlog: 0,
            oldest_human_review_age_hours: None,
            failed_runs_24h: 0,
            terminal_runs_7d: 3,
            oldest_open_task_age_hours: Some(2.0),
        },
        skills: SkillSupplyRow {
            distinct_required_skills: 2,
            tasks_requiring_skills: 3,
            active_agents: 2,
            active_agents_with_declared_capabilities: 2,
        },
        memory: MemoryPressureRow {
            memory_entries: 10,
            memory_bytes: 1_000,
            entries_added_7d: 2,
            bytes_added_7d: 200,
        },
        feedback: FeedbackRow {
            forcing_signals_7d: 1,
            blocking_feedback_7d: 0,
            pending_policy_proposals: 0,
            promoted_skills_30d: 1,
            active_runtime_policies: 1,
        },
        source_heads: SourceHeadsRow {
            task_event_count: 8,
            task_aggregate_count: 4,
            task_max_version: Some(2),
            task_latest_event_at: None,
            run_event_count: 6,
            run_aggregate_count: 3,
            run_max_version: Some(2),
            run_latest_event_at: None,
            terminal_receipt_sequence: 3,
            terminal_receipt_updated_at: None,
            signal_count: 1,
            signal_latest_at: None,
        },
        drift: ProjectionDriftRow {
            checked_aggregates: 4,
            drifted_aggregates: 0,
        },
        lineage: ResourceLineageRow {
            forcing_signals: 1,
            signals_composed_to_tasks: 1,
            tasks_from_signals: 1,
            tasks_from_runs: 1,
            task_bound_runs: 3,
            agent_bound_runs: 3,
            provider_identified_runs: 2,
            human_feedback_events: 1,
            terminal_receipts: 3,
            memory_artifacts_created: 2,
            skills_promoted: 1,
            policy_proposals: 1,
            policies_activated: 1,
        },
        thresholds: Vec::new(),
        attractor: attractor::test_empty(),
        durable: durable::test_observation(None),
        records: records::test_empty(),
    }
}

#[test]
fn report_is_time_coherent_advisory_and_vector_valued() {
    let observed = observation();
    let as_of = Utc.timestamp_opt(1_800_000_000, 0).unwrap();
    let report = build_report(Uuid::nil(), as_of, "100:100:", &observed);
    assert_eq!(report["advisoryOnly"], true);
    assert_eq!(report["snapshotEnvelope"]["asOf"], json!(as_of));
    assert_eq!(
        report["snapshotEnvelope"]["isolation"],
        "repeatable_read_read_only"
    );
    assert_eq!(report["snapshotEnvelope"]["databaseSnapshot"], "100:100:");
    assert_eq!(report["resilienceSnapshot"]["state"], "healthy");
    assert_eq!(report["capacityVector"]["compositeScore"], Value::Null);
    assert_eq!(
        report["capacityVector"]["dimensions"]
            .as_array()
            .unwrap()
            .len(),
        8
    );
    assert_eq!(report["thresholdRegistry"]["ownsThresholds"], false);
    assert_eq!(report["resourceLineage"]["analyticalOnly"], true);
    assert_eq!(
        report["attractorDynamics"]["automaticMeasurementAvailable"],
        true
    );
    assert_eq!(report["attractorDynamics"]["measurementEnabled"], false);
    assert_eq!(
        report["resilienceSnapshot"]["dependencyHealth"]["dependencies"]
            .as_array()
            .unwrap()
            .len(),
        5
    );
}

#[test]
fn composed_feedback_never_executes_or_mutates_authority() {
    let mut observed = observation();
    observed.policy.as_mut().unwrap().occupied_task_slots = 3;
    observed.work.human_review_backlog = 5;
    let proposals = control_proposals(Utc::now(), &observed);
    assert_eq!(proposals["proposalOnly"], true);
    assert_eq!(proposals["changesAdmission"], false);
    assert_eq!(proposals["changesPolicy"], false);
    assert_eq!(proposals["changesTasks"], false);
    let proposals = proposals["proposals"].as_array().unwrap();
    assert!(!proposals.is_empty());
    assert!(
        proposals
            .iter()
            .all(|proposal| proposal["mayExecute"] == false)
    );
    assert!(proposals.iter().all(|proposal| {
        proposal["approvalRequired"].as_str().is_some()
            && proposal["rollbackCriterion"].as_str().is_some()
            && proposal["postChangeObservationWindow"].is_object()
    }));
}

#[test]
fn collapse_risk_requires_combined_capability_loss_and_unknown_is_explicit() {
    let mut observed = observation();
    observed.drift.drifted_aggregates = 2;
    observed.skills.active_agents = 0;
    assert_eq!(resilience_state(&observed), "collapse_risk");
    let snapshot = resilience_snapshot(Utc::now(), &observed);
    assert_eq!(snapshot["mayTriggerResponse"], false);
    assert_eq!(snapshot["criticalCapabilities"][4]["status"], "unknown");
    assert_eq!(
        snapshot["stateInference"]["currentInferenceCanConservativelyStopAtCollapseRisk"],
        true
    );
}

#[test]
fn durable_provider_evidence_affects_resilience_without_declaring_collapse() {
    let mut observed = observation();
    observed.records = records::test_provider("unavailable");
    assert_eq!(resilience_state(&observed), "degraded");
    observed.drift.drifted_aggregates = 1;
    assert_eq!(resilience_state(&observed), "collapse_risk");
    let snapshot = resilience_snapshot(Utc::now(), &observed);
    assert_eq!(snapshot["criticalCapabilities"][4]["status"], "unavailable");
    assert_eq!(snapshot["mayTriggerResponse"], false);
}

#[test]
fn missing_governed_admission_evidence_is_not_healthy() {
    let mut observed = observation();
    observed.policy = None;
    assert_eq!(resilience_state(&observed), "degraded");
    let snapshot = resilience_snapshot(Utc::now(), &observed);
    assert_eq!(snapshot["minimumViableOperatingSet"]["satisfied"], false);
    assert_eq!(snapshot["criticalCapabilities"][1]["status"], "unknown");
}

#[test]
fn collapsed_and_recovering_require_confirmed_durable_episode_evidence() {
    let mut observed = observation();
    observed.drift.drifted_aggregates = 10;
    observed.skills.active_agents = 0;
    assert_eq!(resilience_state(&observed), "collapse_risk");

    observed.durable = durable::test_observation(Some(("collapse", "confirmed")));
    assert_eq!(resilience_state(&observed), "collapsed");

    observed.durable = durable::test_observation(Some(("recovery", "confirmed")));
    assert_eq!(resilience_state(&observed), "recovering");
}

#[sqlx::test(migrations = "./migrations")]
async fn migrated_database_supports_the_complete_read_model(pool: PgPool) {
    let company_id = Uuid::new_v4();
    sqlx::query("INSERT INTO companies(id,slug,display_name) VALUES ($1,$2,$3)")
        .bind(company_id)
        .bind(format!("resilience-{company_id}"))
        .bind("Resilience test company")
        .execute(&pool)
        .await
        .expect("insert company fixture");
    sqlx::query(
        "INSERT INTO company_autonomy_policies(company_id,max_concurrent_runs,daily_budget_usd) VALUES ($1,3,100)",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("insert policy fixture");

    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(&pool, company_id)
        .await
        .expect("begin time-coherent read-only snapshot");
    let as_of: DateTime<Utc> = sqlx::query_scalar("SELECT transaction_timestamp()")
        .fetch_one(&mut *tx)
        .await
        .expect("read database time");
    let database_snapshot: String = sqlx::query_scalar("SELECT pg_current_snapshot()::text")
        .fetch_one(&mut *tx)
        .await
        .expect("read database snapshot");
    let observed = load_observation(&mut tx, company_id)
        .await
        .expect("all resilience queries must match the migrated schema");
    tx.commit().await.expect("commit read-only snapshot");

    let report = build_report(company_id, as_of, &database_snapshot, &observed);
    assert_eq!(report["companyId"], json!(company_id));
    assert_eq!(report["resilienceSnapshot"]["state"], "healthy");
    assert_eq!(
        report["resilienceSnapshot"]["dependencyHealth"]["dependencies"]
            .as_array()
            .unwrap()
            .len(),
        5
    );
    assert_eq!(
        report["capacityVector"]["dimensions"][0]["evidence"]["limit"],
        3
    );
}
