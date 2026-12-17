//! Time-coherent Company-wide resilience intelligence; advisory and record-only.
//! It never mutates admission, policy, tasks, runs, grants, or recovery authority.
use super::{db_err, no_db};
use crate::console::ConsoleState;
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::get,
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use sqlx::{FromRow, Postgres, Transaction};
use uuid::Uuid;
mod attractor;
mod attractor_semantics;
mod commands;
mod definitions;
mod detector;
mod durable;
pub(crate) mod producers;
mod records;
mod threshold_semantics;
pub(crate) mod thresholds;
pub(crate) use definitions::{validate_attractor_definition, validate_minimum_operating_set};
type ApiError = (StatusCode, Json<Value>);
#[derive(Debug, FromRow)]
struct PolicyCapacityRow {
    autonomy_enabled: bool,
    kill_switch: bool,
    max_concurrent_runs: i32,
    daily_budget_usd: Option<f64>,
    occupied_task_slots: i64,
    spend_today_usd: f64,
}
#[derive(Debug, FromRow)]
struct WorkPressureRow {
    open_tasks: i64,
    blocked_tasks: i64,
    dependency_blocked_tasks: i64,
    human_review_backlog: i64,
    oldest_human_review_age_hours: Option<f64>,
    failed_runs_24h: i64,
    terminal_runs_7d: i64,
    oldest_open_task_age_hours: Option<f64>,
}
#[derive(Debug, FromRow)]
struct SkillSupplyRow {
    distinct_required_skills: i64,
    tasks_requiring_skills: i64,
    active_agents: i64,
    active_agents_with_declared_capabilities: i64,
}
#[derive(Debug, FromRow)]
struct MemoryPressureRow {
    memory_entries: i64,
    memory_bytes: i64,
    entries_added_7d: i64,
    bytes_added_7d: i64,
}

#[derive(Debug, FromRow)]
struct FeedbackRow {
    forcing_signals_7d: i64,
    blocking_feedback_7d: i64,
    pending_policy_proposals: i64,
    promoted_skills_30d: i64,
    active_runtime_policies: i64,
}

#[derive(Debug, FromRow)]
struct SourceHeadsRow {
    task_event_count: i64,
    task_aggregate_count: i64,
    task_max_version: Option<i64>,
    task_latest_event_at: Option<DateTime<Utc>>,
    run_event_count: i64,
    run_aggregate_count: i64,
    run_max_version: Option<i64>,
    run_latest_event_at: Option<DateTime<Utc>>,
    terminal_receipt_sequence: i64,
    terminal_receipt_updated_at: Option<DateTime<Utc>>,
    signal_count: i64,
    signal_latest_at: Option<DateTime<Utc>>,
}

#[derive(Debug, FromRow)]
struct ProjectionDriftRow {
    checked_aggregates: i64,
    drifted_aggregates: i64,
}

#[derive(Debug, FromRow)]
struct ResourceLineageRow {
    forcing_signals: i64,
    signals_composed_to_tasks: i64,
    tasks_from_signals: i64,
    tasks_from_runs: i64,
    task_bound_runs: i64,
    agent_bound_runs: i64,
    provider_identified_runs: i64,
    human_feedback_events: i64,
    terminal_receipts: i64,
    memory_artifacts_created: i64,
    skills_promoted: i64,
    policy_proposals: i64,
    policies_activated: i64,
}

#[derive(Debug)]
struct ResilienceObservation {
    policy: Option<PolicyCapacityRow>,
    work: WorkPressureRow,
    skills: SkillSupplyRow,
    memory: MemoryPressureRow,
    feedback: FeedbackRow,
    source_heads: SourceHeadsRow,
    drift: ProjectionDriftRow,
    lineage: ResourceLineageRow,
    thresholds: Vec<thresholds::ActiveThreshold>,
    attractor: attractor::AttractorObservation,
    durable: durable::DurableResilienceObservation,
    records: records::DurableDynamicsRecords,
}

async fn load_policy_capacity(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<Option<PolicyCapacityRow>, sqlx::Error> {
    sqlx::query_as(
        r#"SELECT policy.autonomy_enabled,
                  policy.kill_switch,
                  policy.max_concurrent_runs,
                  policy.daily_budget_usd::float8 AS daily_budget_usd,
                  (SELECT count(DISTINCT run.task_id)::bigint
                     FROM agent_runs run
                    WHERE run.company_id=policy.company_id
                      AND run.status='running'
                      AND run.task_id IS NOT NULL
                      AND run.external_system IN ('hsm','hsm_auto','external_adapter')
                      AND COALESCE(run.meta->>'task_lifecycle_authority','canonical') <> 'none')
                    AS occupied_task_slots,
                  (SELECT COALESCE(sum(event.amount),0)::float8
                     FROM spend_events event
                    WHERE event.company_id=policy.company_id
                      AND event.unit='usd'
                      AND event.created_at >= date_trunc('day', transaction_timestamp()))
                    AS spend_today_usd
             FROM company_autonomy_policies policy
            WHERE policy.company_id=$1"#,
    )
    .bind(company_id)
    .fetch_optional(&mut **tx)
    .await
}

async fn load_work_pressure(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<WorkPressureRow, sqlx::Error> {
    sqlx::query_as(
        r#"SELECT
              count(*) FILTER (WHERE task.state IN ('open','in_progress'))::bigint AS open_tasks,
              count(*) FILTER (WHERE task.state='blocked')::bigint AS blocked_tasks,
              count(*) FILTER (
                  WHERE task.state IN ('open','in_progress') AND EXISTS (
                      SELECT 1 FROM task_dependencies dependency
                      JOIN tasks prerequisite
                        ON prerequisite.company_id=dependency.company_id
                       AND prerequisite.id=dependency.depends_on_task_id
                      WHERE dependency.company_id=task.company_id
                        AND dependency.task_id=task.id
                        AND prerequisite.state NOT IN ('done','closed','cancelled')
                  )
              )::bigint AS dependency_blocked_tasks,
              count(*) FILTER (
                  WHERE task.state IN ('open','in_progress')
                    AND COALESCE(task.requires_human,false)
              )::bigint AS human_review_backlog,
              extract(epoch FROM transaction_timestamp()-min(task.created_at) FILTER (
                  WHERE task.state IN ('open','in_progress')
                    AND COALESCE(task.requires_human,false)
              ))::float8/3600.0 AS oldest_human_review_age_hours,
              (SELECT count(*)::bigint FROM agent_runs run
                WHERE run.company_id=$1 AND run.status='error'
                  AND run.finished_at >= transaction_timestamp()-interval '24 hours')
                AS failed_runs_24h,
              (SELECT count(*)::bigint FROM agent_runs run
                WHERE run.company_id=$1 AND run.status IN ('success','error','cancelled')
                  AND run.finished_at >= transaction_timestamp()-interval '7 days')
                AS terminal_runs_7d,
              extract(epoch FROM transaction_timestamp()-min(task.created_at) FILTER (
                  WHERE task.state IN ('open','in_progress')
              ))::float8/3600.0 AS oldest_open_task_age_hours
           FROM tasks task WHERE task.company_id=$1"#,
    )
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await
}

async fn load_skill_supply(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<SkillSupplyRow, sqlx::Error> {
    sqlx::query_as(
        r#"SELECT
              (SELECT count(DISTINCT reference->>'ref')::bigint
                 FROM tasks task
                 CROSS JOIN LATERAL jsonb_array_elements(
                     CASE WHEN jsonb_typeof(task.capability_refs)='array'
                          THEN task.capability_refs ELSE '[]'::jsonb END
                 ) reference
                WHERE task.company_id=$1
                  AND task.state IN ('open','in_progress')
                  AND reference->>'kind'='skill'
                  AND COALESCE(reference->>'ref','')<>'') AS distinct_required_skills,
              (SELECT count(DISTINCT task.id)::bigint
                 FROM tasks task
                WHERE task.company_id=$1
                  AND task.state IN ('open','in_progress')
                  AND EXISTS (
                      SELECT 1 FROM jsonb_array_elements(
                          CASE WHEN jsonb_typeof(task.capability_refs)='array'
                               THEN task.capability_refs ELSE '[]'::jsonb END
                      ) reference WHERE reference->>'kind'='skill'
                  )) AS tasks_requiring_skills,
              (SELECT count(*)::bigint FROM company_agents agent
                WHERE agent.company_id=$1 AND agent.status='active') AS active_agents,
              (SELECT count(*)::bigint FROM company_agents agent
                WHERE agent.company_id=$1 AND agent.status='active'
                  AND COALESCE(btrim(agent.capabilities),'')<>'')
                AS active_agents_with_declared_capabilities"#,
    )
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await
}

async fn load_memory_pressure(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<MemoryPressureRow, sqlx::Error> {
    sqlx::query_as(
        r#"SELECT count(*)::bigint AS memory_entries,
                  COALESCE(sum(octet_length(title)+octet_length(body)),0)::bigint AS memory_bytes,
                  count(*) FILTER (
                      WHERE created_at >= transaction_timestamp()-interval '7 days'
                  )::bigint AS entries_added_7d,
                  COALESCE(sum(octet_length(title)+octet_length(body)) FILTER (
                      WHERE created_at >= transaction_timestamp()-interval '7 days'
                  ),0)::bigint AS bytes_added_7d
             FROM company_memory_entries WHERE company_id=$1"#,
    )
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await
}

async fn load_feedback(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<FeedbackRow, sqlx::Error> {
    sqlx::query_as(
        r#"SELECT
              (SELECT count(*)::bigint FROM intelligence_signals signal
                WHERE signal.company_id=$1
                  AND signal.created_at >= transaction_timestamp()-interval '7 days')
                AS forcing_signals_7d,
              (SELECT count(*)::bigint FROM run_feedback_events feedback
                WHERE feedback.company_id=$1 AND feedback.kind IN ('blocker','correction')
                  AND feedback.created_at >= transaction_timestamp()-interval '7 days')
                AS blocking_feedback_7d,
              (SELECT count(*)::bigint FROM runtime_policy_deltas delta
                WHERE delta.company_id=$1 AND delta.status='pending_review')
                AS pending_policy_proposals,
              (SELECT count(*)::bigint FROM trace_skill_promotions promotion
                WHERE promotion.company_id=$1 AND promotion.status='promoted'
                  AND promotion.updated_at >= transaction_timestamp()-interval '30 days')
                AS promoted_skills_30d,
              (SELECT count(*)::bigint FROM runtime_policy_versions policy
                WHERE policy.company_id=$1 AND policy.is_active) AS active_runtime_policies"#,
    )
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await
}

async fn load_source_heads(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<SourceHeadsRow, sqlx::Error> {
    sqlx::query_as(
        r#"SELECT
              (SELECT count(*)::bigint FROM company_task_state_events event
                WHERE event.company_id=$1) AS task_event_count,
              (SELECT count(DISTINCT event.task_id)::bigint FROM company_task_state_events event
                WHERE event.company_id=$1) AS task_aggregate_count,
              (SELECT max(event.aggregate_version) FROM company_task_state_events event
                WHERE event.company_id=$1) AS task_max_version,
              (SELECT max(event.created_at) FROM company_task_state_events event
                WHERE event.company_id=$1) AS task_latest_event_at,
              (SELECT count(*)::bigint FROM company_run_lifecycle_events event
                WHERE event.company_id=$1) AS run_event_count,
              (SELECT count(DISTINCT event.run_id)::bigint FROM company_run_lifecycle_events event
                WHERE event.company_id=$1) AS run_aggregate_count,
              (SELECT max(event.aggregate_version) FROM company_run_lifecycle_events event
                WHERE event.company_id=$1) AS run_max_version,
              (SELECT max(event.created_at) FROM company_run_lifecycle_events event
                WHERE event.company_id=$1) AS run_latest_event_at,
              COALESCE((SELECT head.last_sequence FROM company_terminal_receipt_heads head
                WHERE head.company_id=$1),0)::bigint AS terminal_receipt_sequence,
              (SELECT head.updated_at FROM company_terminal_receipt_heads head
                WHERE head.company_id=$1) AS terminal_receipt_updated_at,
              (SELECT count(*)::bigint FROM intelligence_signals signal
                WHERE signal.company_id=$1) AS signal_count,
              (SELECT max(signal.created_at) FROM intelligence_signals signal
                WHERE signal.company_id=$1) AS signal_latest_at"#,
    )
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await
}

async fn load_projection_drift(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<ProjectionDriftRow, sqlx::Error> {
    sqlx::query_as(
        r#"SELECT count(*)::bigint AS checked_aggregates,
                  count(*) FILTER (WHERE has_drift)::bigint AS drifted_aggregates
             FROM company_task_state_projection_drift($1)"#,
    )
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await
}

async fn load_resource_lineage(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<ResourceLineageRow, sqlx::Error> {
    sqlx::query_as(
        r#"SELECT
              (SELECT count(*)::bigint FROM intelligence_signals signal
                WHERE signal.company_id=$1
                  AND signal.created_at >= transaction_timestamp()-interval '30 days')
                AS forcing_signals,
              (SELECT count(*)::bigint FROM intelligence_signals signal
                WHERE signal.company_id=$1 AND signal.composed_task_id IS NOT NULL
                  AND signal.created_at >= transaction_timestamp()-interval '30 days')
                AS signals_composed_to_tasks,
              (SELECT count(*)::bigint FROM tasks task
                WHERE task.company_id=$1 AND task.source_signal_id IS NOT NULL
                  AND task.created_at >= transaction_timestamp()-interval '30 days')
                AS tasks_from_signals,
              (SELECT count(*)::bigint FROM tasks task
                WHERE task.company_id=$1
                  AND (task.source_run_id IS NOT NULL OR task.source_feedback_event_id IS NOT NULL)
                  AND task.created_at >= transaction_timestamp()-interval '30 days')
                AS tasks_from_runs,
              (SELECT count(*)::bigint FROM agent_runs run
                WHERE run.company_id=$1 AND run.task_id IS NOT NULL
                  AND run.started_at >= transaction_timestamp()-interval '30 days')
                AS task_bound_runs,
              (SELECT count(*)::bigint FROM agent_runs run
                WHERE run.company_id=$1 AND run.company_agent_id IS NOT NULL
                  AND run.started_at >= transaction_timestamp()-interval '30 days')
                AS agent_bound_runs,
              (SELECT count(*)::bigint FROM agent_runs run
                WHERE run.company_id=$1
                  AND COALESCE(run.meta->>'provider','')<>''
                  AND run.started_at >= transaction_timestamp()-interval '30 days')
                AS provider_identified_runs,
              (SELECT count(*)::bigint FROM run_feedback_events feedback
                WHERE feedback.company_id=$1
                  AND feedback.created_at >= transaction_timestamp()-interval '30 days')
                AS human_feedback_events,
              (SELECT count(*)::bigint FROM company_terminal_receipts receipt
                WHERE receipt.company_id=$1
                  AND receipt.created_at >= transaction_timestamp()-interval '30 days')
                AS terminal_receipts,
              (SELECT count(*)::bigint FROM company_memory_entries memory
                WHERE memory.company_id=$1
                  AND memory.created_at >= transaction_timestamp()-interval '30 days')
                AS memory_artifacts_created,
              (SELECT count(*)::bigint FROM trace_skill_promotions promotion
                WHERE promotion.company_id=$1 AND promotion.status='promoted'
                  AND promotion.updated_at >= transaction_timestamp()-interval '30 days')
                AS skills_promoted,
              (SELECT count(*)::bigint FROM runtime_policy_deltas delta
                WHERE delta.company_id=$1
                  AND delta.created_at >= transaction_timestamp()-interval '30 days')
                AS policy_proposals,
              (SELECT count(*)::bigint FROM runtime_policy_versions policy
                WHERE policy.company_id=$1
                  AND policy.activated_at >= transaction_timestamp()-interval '30 days')
                AS policies_activated"#,
    )
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await
}

async fn load_observation(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<ResilienceObservation, sqlx::Error> {
    Ok(ResilienceObservation {
        policy: load_policy_capacity(tx, company_id).await?,
        work: load_work_pressure(tx, company_id).await?,
        skills: load_skill_supply(tx, company_id).await?,
        memory: load_memory_pressure(tx, company_id).await?,
        feedback: load_feedback(tx, company_id).await?,
        source_heads: load_source_heads(tx, company_id).await?,
        drift: load_projection_drift(tx, company_id).await?,
        lineage: load_resource_lineage(tx, company_id).await?,
        thresholds: thresholds::load(tx, company_id).await?,
        attractor: attractor::load(tx, company_id).await?,
        durable: durable::load(tx, company_id).await?,
        records: records::load(tx, company_id).await?,
    })
}

fn capacity_saturated(policy: Option<&PolicyCapacityRow>) -> bool {
    policy.is_some_and(|policy| policy.occupied_task_slots >= i64::from(policy.max_concurrent_runs))
}

fn budget_exhausted(policy: Option<&PolicyCapacityRow>) -> bool {
    policy.is_some_and(|policy| {
        policy
            .daily_budget_usd
            .is_some_and(|limit| policy.spend_today_usd >= limit)
    })
}

fn resilience_state(observation: &ResilienceObservation) -> &'static str {
    if let Some(state) = durable::explicit_state(&observation.durable) {
        return state;
    }
    let workforce_unavailable =
        observation.work.open_tasks > 0 && observation.skills.active_agents == 0;
    let integrity_lost = observation.drift.drifted_aggregates > 0;
    let provider_health = records::provider_health(&observation.records);
    let provider_unavailable = provider_health == "unavailable";
    if [integrity_lost, workforce_unavailable, provider_unavailable]
        .into_iter()
        .filter(|lost| *lost)
        .count()
        >= 2
    {
        return "collapse_risk";
    }
    if integrity_lost
        || workforce_unavailable
        || observation.policy.is_none()
        || budget_exhausted(observation.policy.as_ref())
        || observation
            .policy
            .as_ref()
            .is_some_and(|policy| policy.kill_switch || !policy.autonomy_enabled)
        || matches!(provider_health, "degraded" | "unavailable")
    {
        return "degraded";
    }
    if capacity_saturated(observation.policy.as_ref())
        || observation.work.blocked_tasks > 0
        || observation.work.human_review_backlog > 0
        || observation.work.failed_runs_24h > 0
        || provider_health == "stressed"
    {
        return "stressed";
    }
    "healthy"
}

fn snapshot_envelope(
    as_of: DateTime<Utc>,
    database_snapshot: &str,
    isolation: &str,
    observation: &ResilienceObservation,
) -> Value {
    let heads = &observation.source_heads;
    let provider_snapshot = records::provider_snapshot_evidence(&observation.records);
    let provider_observed_at = provider_snapshot.and_then(|snapshot| snapshot.get("evidenceAsOf"));
    let drift_status = if observation.drift.drifted_aggregates == 0 {
        "in_sync"
    } else {
        "drift_detected"
    };
    json!({
        "schema":"company_state_snapshot_envelope.v1",
        "asOf":as_of,
        "databaseSnapshot":database_snapshot,
        "databaseTimeSource":"transaction_timestamp",
        "isolation":isolation,
        "crossDomainAtomicity":"all_report_queries_share_one_postgres_snapshot",
        "sourceStreamHeads":[
            {
                "stream":"company_task_state_events",
                "eventCount":heads.task_event_count,
                "aggregateCount":heads.task_aggregate_count,
                "maximumAggregateVersion":heads.task_max_version,
                "latestEventAt":heads.task_latest_event_at
            },
            {
                "stream":"company_run_lifecycle_events",
                "eventCount":heads.run_event_count,
                "aggregateCount":heads.run_aggregate_count,
                "maximumAggregateVersion":heads.run_max_version,
                "latestEventAt":heads.run_latest_event_at
            },
            {
                "stream":"company_terminal_receipts",
                "sequence":heads.terminal_receipt_sequence,
                "latestEventAt":heads.terminal_receipt_updated_at
            },
            {
                "stream":"intelligence_signals",
                "eventCount":heads.signal_count,
                "latestEventAt":heads.signal_latest_at
            },
            durable::episode_stream_head(&observation.durable),
            attractor::stream_head(&observation.attractor),
            {
                "stream":"company_resilience_durable_records",
                "heads":records::stream_heads(&observation.records)
            }
        ],
        "projectionDrift":{
            "status":drift_status,
            "checkedAggregates":observation.drift.checked_aggregates,
            "driftedAggregates":observation.drift.drifted_aggregates,
            "checkedProjections":["task_state"],
            "uncheckedProjections":["task_metadata","run_lifecycle","memory","authority","workflow"],
            "coverage":"partial_explicit"
        },
        "freshnessWindows":[
            {
                "source":"transactional_company_state",
                "observedAt":as_of,
                "maximumAgeSeconds":0,
                "status":"coherent_as_of"
            },
            {
                "source":"provider_quota_and_upstream_health",
                "observedAt":provider_observed_at,
                "maximumAgeSeconds":null,
                "status":if provider_snapshot.is_some() {"durable_external_evidence_time"} else {"not_observed"}
            }
        ]
    })
}

fn resilience_snapshot(as_of: DateTime<Utc>, observation: &ResilienceObservation) -> Value {
    let state = resilience_state(observation);
    let policy_present = observation.policy.is_some();
    let admission_status = match observation.policy.as_ref() {
        None => "unknown",
        Some(policy) if policy.kill_switch || !policy.autonomy_enabled => {
            "intentionally_restricted"
        }
        Some(_) => "available",
    };
    let state_integrity = if observation.drift.drifted_aggregates > 0 {
        "unavailable"
    } else {
        "partially_verified"
    };
    let workforce = if observation.work.open_tasks > 0 && observation.skills.active_agents == 0 {
        "unavailable"
    } else {
        "available"
    };
    // A company with no terminal receipt head at all (sequence coalesced to
    // 0, updated_at null) has produced no outcome evidence to read -- that is
    // unknown, not healthy. Reporting it as "available" would contradict this
    // same snapshot's own `unknownEvidenceNeverCountsAsCapabilityHealthy`.
    let outcome_evidence_status = if observation.source_heads.terminal_receipt_sequence > 0
        || observation.source_heads.terminal_receipt_updated_at.is_some()
    {
        "available"
    } else {
        "unknown"
    };
    let provider_health = records::provider_health(&observation.records);
    let provider_evidence = records::provider_snapshot_evidence(&observation.records);
    let minimum_operating_set = match durable::company_minimum_operating_set(&observation.durable) {
        Some(definition) => json!({
            "source":"company_configuration",
            "definition":definition,
            "satisfied":null,
            "satisfactionStatus":"definition_present_evidence_mapping_required",
            "automaticResponseAuthority":false
        }),
        None => json!({
            "source":"platform_default_v1",
            "capabilities":["truthful_state","governed_admission","outcome_evidence"],
            "policyConfigured":policy_present,
            "satisfied":observation.drift.drifted_aggregates==0 && policy_present,
            "customCompanyDefinition":"not_configured"
        }),
    };
    json!({
        "schema":"company_resilience_snapshot.v1",
        "state":state,
        "supportedStates":["healthy","stressed","degraded","collapse_risk","collapsed","recovering"],
        "stateInference":{
            "collapsedAndRecoveringRequireExplicitCrossCapabilityEvidence":true,
            "unknownEvidenceNeverCountsAsCapabilityHealthy":true,
            "unknownExternalEvidenceOutsideTheMinimumSetIsNotInventedAsFailure":true,
            "currentInferenceCanConservativelyStopAtCollapseRisk":true
        },
        "advisoryOnly":true,
        "mayTriggerResponse":false,
        "evidenceTime":as_of,
        "criticalCapabilities":[
            {"id":"truthful_state","status":state_integrity,"evidence":"task_state_projection_drift"},
            {"id":"governed_admission","status":admission_status,"evidence":"company_autonomy_policies"},
            {"id":"workforce_supply","status":workforce,"evidence":"company_agents_and_open_tasks"},
            {"id":"outcome_evidence","status":outcome_evidence_status,"evidence":"company_terminal_receipt_head_readable"},
            {"id":"provider_access","status":provider_health,"evidence":"company_provider_observation_snapshot"},
            {"id":"human_review","status":if observation.work.human_review_backlog>0 {"stressed"} else {"available"},"evidence":"requires_human_task_backlog"}
        ],
        "dependencyHealth":{
            "status":if observation.work.dependency_blocked_tasks>0 {"stressed"} else {"available"},
            "dependencyBlockedTasks":observation.work.dependency_blocked_tasks,
            "providerDependency":provider_health,
            "coverage":"task_graph_plus_durable_external_provider_observations",
            "dependencies":[
                {"id":"primary_database","status":"available","evidence":"repeatable_read_snapshot_established"},
                {"id":"task_state_projection","status":state_integrity,"evidence":"company_task_state_projection_drift"},
                {"id":"admission_policy","status":if policy_present {"available"} else {"unknown"},"evidence":"company_autonomy_policies"},
                {"id":"provider_and_quota","status":provider_health,"evidence":provider_evidence},
                {"id":"human_review_queue","status":if observation.work.human_review_backlog>0 {"stressed"} else {"available"},"evidence":"requires_human_task_backlog"}
            ]
        },
        "minimumViableOperatingSet":minimum_operating_set,
        "lossOfComplexityIndicators":{
            "blockedTasks":observation.work.blocked_tasks,
            "openTasksWithoutActiveAgents":if observation.skills.active_agents==0 {observation.work.open_tasks} else {0},
            "driftedTaskStateAggregates":observation.drift.drifted_aggregates,
            "killSwitchEngaged":observation.policy.as_ref().is_some_and(|policy| policy.kill_switch),
            "autonomyDisabled":observation.policy.as_ref().is_some_and(|policy| !policy.autonomy_enabled),
            "providerHealthUnknown":provider_health=="unknown"
        },
        "recoveryObjectives":[
            {"capability":"truthful_state","objective":"zero_detected_projection_drift","actionAuthority":"separate_repair_approval_required"},
            {"capability":"governed_admission","objective":"policy_present_and_explicit_operating_mode","actionAuthority":"company_autonomy_policy_owner"},
            {"capability":"outcome_evidence","objective":"terminal_receipt_chain_readable","actionAuthority":"ledger_reconciliation_policy"}
        ]
    })
}

fn capacity_vector(as_of: DateTime<Utc>, observation: &ResilienceObservation) -> Value {
    let policy = observation.policy.as_ref();
    let execution = policy.map(|policy| {
        json!({
            "status":if policy.occupied_task_slots>=i64::from(policy.max_concurrent_runs) {"saturated"} else {"available"},
            "used":policy.occupied_task_slots,
            "limit":policy.max_concurrent_runs,
            "remaining":(i64::from(policy.max_concurrent_runs)-policy.occupied_task_slots).max(0),
            "unit":"canonical_task_slots",
            "authority":"company_autonomy_policies.max_concurrent_runs"
        })
    }).unwrap_or_else(|| json!({"status":"unknown","reason":"company_autonomy_policy_missing"}));
    let budget = policy
        .map(|policy| {
            json!({
                "status":match policy.daily_budget_usd {
                    None=>"unbounded_by_this_policy",
                    Some(limit) if policy.spend_today_usd>=limit=>"saturated",
                    Some(_)=>"available"
                },
                "used":policy.spend_today_usd,
                "limit":policy.daily_budget_usd,
                "unit":"usd_per_database_day",
                "authority":"company_autonomy_policies.daily_budget_usd"
            })
        })
        .unwrap_or_else(|| json!({"status":"unknown","reason":"company_autonomy_policy_missing"}));
    let provider_quota = records::provider_snapshot_evidence(&observation.records)
        .map(|snapshot| {
            json!({
                "status":records::provider_health(&observation.records),
                "snapshot":snapshot
            })
        })
        .unwrap_or_else(|| json!({"status":"not_observed","limit":null,"used":null}));
    json!({
        "schema":"company_capacity_vector.v1",
        "asOf":as_of,
        "compositeScore":null,
        "dimensions":[
            {"id":"canonical_execution_slots","kind":"hard_ceiling","evidence":execution},
            {"id":"daily_company_budget","kind":"hard_ceiling","evidence":budget},
            {"id":"scarce_skill_supply","kind":"observational", "evidence":{
                "status":"partial",
                "distinctRequiredSkills":observation.skills.distinct_required_skills,
                "tasksRequiringSkills":observation.skills.tasks_requiring_skills,
                "activeAgents":observation.skills.active_agents,
                "agentsWithDeclaredCapabilities":observation.skills.active_agents_with_declared_capabilities,
                "limit":null,
                "limitation":"agent_capabilities_are_not_yet_normalized_against_task_skill_refs"
            }},
            {"id":"human_review_throughput","kind":"observational", "evidence":{
                "status":if observation.work.human_review_backlog>0 {"pressure_observed"} else {"no_backlog_observed"},
                "backlog":observation.work.human_review_backlog,
                "oldestAgeHours":observation.work.oldest_human_review_age_hours,
                "throughputLimit":null,
                "slaBoundary":null
            }},
            {"id":"provider_quota","kind":"external", "evidence":provider_quota},
            {"id":"queue_age_and_sla","kind":"observational", "evidence":{
                "status":"observed_without_policy_boundary",
                "openTasks":observation.work.open_tasks,
                "oldestOpenTaskAgeHours":observation.work.oldest_open_task_age_hours,
                "slaBoundaryHours":null
            }},
            {"id":"memory_context_growth","kind":"observational", "evidence":{
                "status":"observed_without_policy_boundary",
                "entries":observation.memory.memory_entries,
                "bytes":observation.memory.memory_bytes,
                "entriesAdded7d":observation.memory.entries_added_7d,
                "bytesAdded7d":observation.memory.bytes_added_7d,
                "limit":null
            }},
            {"id":"quality_degradation","kind":"ratchet", "evidence":{
                "status":if observation.thresholds.iter().any(|threshold| threshold.family=="quality") {"bounds_projected"} else {"unbounded"},
                "activeBoundCount":observation.thresholds.iter().filter(|threshold| threshold.family=="quality").count(),
                "currentDistance":observation.thresholds.iter().filter(|threshold| threshold.family=="quality").filter_map(thresholds::ActiveThreshold::current_distance).reduce(f64::min)
            }}
        ]
    })
}

fn threshold_registry(observation: &ResilienceObservation) -> Value {
    thresholds::registry(&observation.thresholds, |owner, key, version| {
        records::latest_threshold_crossing(&observation.records, owner, key, version).cloned()
    })
}

fn resource_lineage(observation: &ResilienceObservation) -> Value {
    let row = &observation.lineage;
    json!({
        "schema":"company_resource_lineage.v1",
        "windowDays":30,
        "analyticalOnly":true,
        "coverage":"aggregate_partial",
        "stages":[
            {"id":"forcing","signals":row.forcing_signals},
            {"id":"work","signalsComposedToTasks":row.signals_composed_to_tasks,"tasksFromSignals":row.tasks_from_signals,"tasksFromRunsOrFeedback":row.tasks_from_runs},
            {"id":"inputs","taskBoundRuns":row.task_bound_runs,"agentBoundRuns":row.agent_bound_runs,"providerIdentifiedRuns":row.provider_identified_runs,"humanFeedbackEvents":row.human_feedback_events},
            {"id":"output_evidence","terminalReceipts":row.terminal_receipts},
            {"id":"reuse","memoryArtifactsCreated":row.memory_artifacts_created,"skillsPromoted":row.skills_promoted,"policyProposals":row.policy_proposals,"policiesActivated":row.policies_activated}
        ],
        "links":[
            {"from":"forcing","to":"work","observed":row.signals_composed_to_tasks},
            {"from":"work","to":"inputs","observed":row.task_bound_runs},
            {"from":"inputs","to":"output_evidence","observed":row.terminal_receipts},
            {"from":"output_evidence","to":"reuse","observed":row.memory_artifacts_created+row.skills_promoted+row.policy_proposals}
        ],
        "missingAttribution":[
            "tool_and_provider_resource_quantity_per_output",
            "human_review_time_per_lineage",
            "memory_retrieval_consumption_and_downstream_value",
            "cross-stage_conversion_identity_beyond_aggregate_counts"
        ]
    })
}

fn feedback_evidence(observation: &ResilienceObservation) -> Value {
    let feedback = &observation.feedback;
    json!({
        "schema":"company_feedback_evidence.v1",
        "observationalOnly":true,
        "windowDays":7,
        "forcingSignals":feedback.forcing_signals_7d,
        "blockingOrCorrectiveFeedback":feedback.blocking_feedback_7d,
        "terminalRuns":observation.work.terminal_runs_7d,
        "pendingPolicyProposals":feedback.pending_policy_proposals,
        "promotedSkills30d":feedback.promoted_skills_30d,
        "activeRuntimePolicies":feedback.active_runtime_policies,
        "composition":"signals_are_inputs_to_draft_control_proposals_only",
        "changesAdmission":false
    })
}

fn control_proposals(as_of: DateTime<Utc>, observation: &ResilienceObservation) -> Value {
    let mut proposals = Vec::new();
    let state = resilience_state(observation);
    if observation.drift.drifted_aggregates > 0 {
        proposals.push(json!({
            "schema":"company_control_proposal.v1",
            "id":"review-task-state-projection-drift",
            "status":"draft",
            "mayExecute":false,
            "evidence":["snapshotEnvelope.projectionDrift"],
            "proposedChange":{"kind":"request_independent_projection_verification","target":"task_state"},
            "expectedEffect":"restore confidence in the truthful-state capability before further cross-domain decisions",
            "independentVerification":"replay_against_projection_and_attribute_each_drift",
            "approvalRequired":"projection_repair_policy_owner",
            "rollbackCriterion":"repair_changes_any_canonical_event_or_increases_drift",
            "postChangeObservationWindow":{"durationHours":24,"measures":["drifted_aggregates","new_task_state_events"]}
        }));
    }
    let pressure_count = i32::from(capacity_saturated(observation.policy.as_ref()))
        + i32::from(budget_exhausted(observation.policy.as_ref()))
        + i32::from(observation.work.human_review_backlog > 0)
        + i32::from(observation.work.failed_runs_24h > 0);
    if pressure_count >= 2 {
        proposals.push(json!({
            "schema":"company_control_proposal.v1",
            "id":"review-composed-capacity-pressure",
            "status":"draft",
            "mayExecute":false,
            "evidence":["capacityVector","resilienceSnapshot.lossOfComplexityIndicators"],
            "proposedChange":{"kind":"review_capacity_and_work_mix","target":"company_autonomy_policy_and_backlog"},
            "expectedEffect":"reduce pressure without hiding which capacity dimension is saturated",
            "independentVerification":"confirm_each_pressure_signal_against_its_own_owner_and_boundary",
            "approvalRequired":"human_or_policy_owner",
            "rollbackCriterion":"quality_or_queue_age_worsens_after_any_approved_change",
            "postChangeObservationWindow":{"durationHours":24,"measures":["occupied_task_slots","daily_spend_usd","human_review_backlog","failed_runs_24h"]}
        }));
    }
    if state == "collapse_risk" {
        proposals.push(json!({
            "schema":"company_control_proposal.v1",
            "id":"review-minimum-viable-operating-set",
            "status":"draft",
            "mayExecute":false,
            "evidence":["resilienceSnapshot.minimumViableOperatingSet","resilienceSnapshot.criticalCapabilities"],
            "proposedChange":{"kind":"request_resilience_response_review","target":"minimum_viable_operating_set"},
            "expectedEffect":"establish a bounded recovery objective before any response action",
            "independentVerification":"verify_capability_loss_and_dependency_health",
            "approvalRequired":"separately_approved_resilience_response_policy",
            "rollbackCriterion":"response_reduces_truthfulness_or_removes_human_override",
            "postChangeObservationWindow":{"durationHours":48,"measures":["resilience_state","critical_capabilities","projection_drift"]}
        }));
    }
    json!({
        "schema":"company_control_proposals.v1",
        "generatedAt":as_of,
        "proposalOnly":true,
        "changesAdmission":false,
        "changesPolicy":false,
        "changesTasks":false,
        "activationPath":["independent_verification","human_or_policy_approval","separate_activation","post_transition_measurement"],
        "proposals":proposals
    })
}

fn build_report(
    company_id: Uuid,
    as_of: DateTime<Utc>,
    database_snapshot: &str,
    observation: &ResilienceObservation,
) -> Value {
    json!({
        "schema":"company_resilience_intelligence.v1",
        "companyId":company_id,
        "generatedAt":as_of,
        "advisoryOnly":true,
        "snapshotEnvelope":snapshot_envelope(
            as_of,database_snapshot,"repeatable_read_read_only",observation
        ),
        "resilienceSnapshot":resilience_snapshot(as_of,observation),
        "feedbackEvidence":feedback_evidence(observation),
        "controlProposals":control_proposals(as_of,observation),
        "capacityVector":capacity_vector(as_of,observation),
        "thresholdRegistry":threshold_registry(observation),
        "resourceLineage":resource_lineage(observation),
        "operatingModel":durable::operating_model(&observation.durable),
        "attractorDynamics":attractor::report(
            &observation.attractor,
            durable::company_attractor_definition(&observation.durable),
            durable::configuration_version(&observation.durable),
            as_of
        ),
        "resilienceEpisodes":durable::episode_history(&observation.durable),
        "overshootDetectors":records::overshoot_detectors(&observation.records),
        "providerObservationSnapshot":records::provider_snapshot(&observation.records),
        "thresholdCrossingHistory":records::threshold_history(&observation.records),
        "resilienceResponseLifecycles":records::response_lifecycles(&observation.records),
        "outputAttributions":records::output_attributions(&observation.records)
    })
}

async fn resilience_intelligence(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let Some(pool) = st.company_db_read_only.as_ref() else {
        return Err(no_db());
    };
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db_err("begin resilience snapshot", error))?;
    super::http_ops::require_company_read_principal_tx(&mut tx, company_id, &headers).await?;
    let company_exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companies WHERE id=$1)")
            .bind(company_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|error| db_err("verify resilience company", error))?;
    if !company_exists {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"company not found"})),
        ));
    }
    let as_of: DateTime<Utc> = sqlx::query_scalar("SELECT transaction_timestamp()")
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| db_err("read resilience evidence time", error))?;
    let database_snapshot: String = sqlx::query_scalar("SELECT pg_current_snapshot()::text")
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| db_err("capture resilience database snapshot", error))?;
    let observation = load_observation(&mut tx, company_id)
        .await
        .map_err(|error| db_err("load resilience intelligence", error))?;
    tx.commit()
        .await
        .map_err(|error| db_err("commit resilience snapshot", error))?;
    Ok(Json(build_report(
        company_id,
        as_of,
        &database_snapshot,
        &observation,
    )))
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/intelligence/resilience",
            get(resilience_intelligence),
        )
        .merge(records::router())
        .merge(producers::router())
        .merge(commands::router())
}

#[cfg(test)]
mod tests;
