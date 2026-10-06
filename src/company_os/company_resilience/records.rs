use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::get,
    Json, Router,
};
#[cfg(test)]
use chrono::Utc;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, Postgres, Transaction};
use uuid::Uuid;

use crate::company_os::{db_err, no_db};
use crate::console::ConsoleState;

use super::ApiError;

const MAX_THRESHOLD_PAGE_SIZE: i64 = 200;

#[derive(Debug)]
pub(super) struct ThresholdCrossingPage {
    crossings: Vec<Value>,
    total_count: i64,
    next_cursor: Option<Uuid>,
}

#[derive(Debug)]
pub(super) struct DurableDynamicsRecords {
    provider_snapshot: Option<Value>,
    threshold_crossings: Vec<Value>,
    latest_threshold_crossings: Vec<Value>,
    overshoot_detector_policies: Vec<Value>,
    response_policies: Vec<Value>,
    response_lifecycles: Vec<Value>,
    output_attributions: Vec<Value>,
    stream_heads: Value,
}

pub(super) async fn load(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<DurableDynamicsRecords, sqlx::Error> {
    // Health must be combined per provider, not per posted snapshot: the
    // broker producer (producers.rs) writes one-provider snapshots per run
    // (expected_provider_count hardcoded to 1), so picking "the most recent
    // complete snapshot" let a later healthy report from provider B replace
    // an earlier unavailable report from provider A. Taking the latest
    // observation per distinct provider key keeps every provider's current
    // status visible regardless of which run or snapshot last touched it.
    let provider_snapshot = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"SELECT jsonb_build_object(
                'schema','company_provider_observation_snapshot.v1',
                'evidenceAsOf',min(latest.evidence_as_of),
                'recordedAt',min(latest.recorded_at),
                'source','latest_observation_per_provider',
                'providerCount',count(*),
                'observations',jsonb_agg(jsonb_build_object(
                    'id',latest.id,
                    'providerKey',latest.provider_key,
                    'health',latest.health,
                    'quota',latest.quota,
                    'details',latest.details
                ) ORDER BY latest.provider_key)
            )
            FROM (
                SELECT DISTINCT ON (observation.provider_key)
                       observation.id,observation.provider_key,observation.health,
                       observation.quota,observation.details,
                       observation.evidence_as_of,observation.recorded_at
                  FROM company_provider_observations observation
                 WHERE observation.company_id=$1
                 ORDER BY observation.provider_key,
                          observation.evidence_as_of DESC,observation.recorded_at DESC,
                          observation.id DESC
            ) latest
            HAVING count(*)>0"#,
    )
    .bind(company_id)
    .fetch_optional(&mut **tx)
    .await?
    .map(|row| row.0);

    let threshold_crossings = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"SELECT jsonb_build_object(
                'id',event.id,
                'snapshotId',event.snapshot_id,
                'owner',event.threshold_owner,
                'key',event.threshold_key,
                'version',event.threshold_version,
                'metric',event.metric,
                'boundarySemantics',event.boundary_semantics,
                'observedValue',event.observed_value,
                'boundaryValue',event.boundary_value,
                'distance',CASE event.boundary_semantics->>'operator'
                    WHEN '<=' THEN event.boundary_value-event.observed_value
                    ELSE event.observed_value-event.boundary_value
                END,
                'crossing',event.crossing,
                'affectedTransition',event.affected_transition,
                'failureBehavior',event.failure_behavior,
                'source',event.source,
                'evidenceAsOf',event.evidence_as_of,
                'recordedAt',event.recorded_at
            )
            FROM company_threshold_crossing_events event
            WHERE event.company_id=$1
            ORDER BY event.evidence_as_of DESC,event.recorded_at DESC,event.id DESC
            LIMIT 200"#,
    )
    .bind(company_id)
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .map(|row| row.0)
    .collect();

    let latest_threshold_crossings = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"SELECT DISTINCT ON (event.threshold_owner,event.threshold_key,event.threshold_version)
                jsonb_build_object(
                    'id',event.id,
                    'snapshotId',event.snapshot_id,
                    'owner',event.threshold_owner,
                    'key',event.threshold_key,
                    'version',event.threshold_version,
                    'metric',event.metric,
                    'boundarySemantics',event.boundary_semantics,
                    'observedValue',event.observed_value,
                    'boundaryValue',event.boundary_value,
                    'distance',CASE event.boundary_semantics->>'operator'
                        WHEN '<=' THEN event.boundary_value-event.observed_value
                        ELSE event.observed_value-event.boundary_value
                    END,
                    'crossing',event.crossing,
                    'affectedTransition',event.affected_transition,
                    'failureBehavior',event.failure_behavior,
                    'source',event.source,
                    'evidenceAsOf',event.evidence_as_of,
                    'recordedAt',event.recorded_at
                )
            FROM company_threshold_crossing_events event
            WHERE event.company_id=$1
            ORDER BY event.threshold_owner,event.threshold_key,event.threshold_version,
                     event.evidence_as_of DESC,event.recorded_at DESC,event.id DESC"#,
    )
    .bind(company_id)
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .map(|row| row.0)
    .collect();

    let overshoot_detector_policies = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"SELECT jsonb_build_object(
                'policyId',policy.id,
                'detectorKey',policy.detector_key,
                'version',policy.version,
                'name',policy.name,
                'approvalRequestId',policy.approval_request_id,
                'affectedCapacityDimensions',policy.affected_capacity_dimensions,
                'conditions',policy.conditions,
                'persistenceSeconds',policy.persistence_seconds,
                'sampleIntervalSeconds',policy.sample_interval_seconds,
                'freshnessSeconds',policy.freshness_seconds,
                'cooldownSeconds',policy.cooldown_seconds,
                'maxOpenEpisodes',policy.max_open_episodes,
                'missingEvidenceBehavior',policy.missing_evidence_behavior,
                'resolutionConditions',policy.resolution_conditions,
                'effectiveAt',policy.effective_at,
                'expiresAt',policy.expires_at,
                'registeredBy',policy.registered_by,
                'registeredAt',policy.registered_at,
                'currentlyEffective',(
                    policy.effective_at<=transaction_timestamp()
                    AND policy.expires_at>transaction_timestamp()
                    AND policy.version=(
                        SELECT max(candidate.version)
                          FROM company_overshoot_detector_policies candidate
                         WHERE candidate.company_id=policy.company_id
                           AND candidate.detector_key=policy.detector_key
                           AND candidate.effective_at<=transaction_timestamp()
                           AND candidate.expires_at>transaction_timestamp()
                    )
                ),
                'latestEvaluation',CASE WHEN state.policy_id IS NULL THEN NULL ELSE
                    jsonb_build_object(
                        'observedAt',state.last_evaluated_at,
                        'status',state.last_status,
                        'conditionMetSince',state.condition_met_since,
                        'evidence',state.last_evidence_snapshot,
                        'lastEpisodeId',state.last_episode_id,
                        'lastEpisodeOpenedAt',state.last_episode_opened_at
                    ) END,
                'boundedAuthority','evidence_only_observation',
                'canConfirmEpisode',false,
                'changesExecution',false
            )
            FROM company_overshoot_detector_policies policy
            LEFT JOIN company_overshoot_detector_state state
              ON state.company_id=policy.company_id
             AND state.policy_id=policy.id
             AND state.policy_version=policy.version
            WHERE policy.company_id=$1
            ORDER BY policy.detector_key,policy.version DESC
            LIMIT 100"#,
    )
    .bind(company_id)
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .map(|row| row.0)
    .collect();

    let response_policies = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"SELECT jsonb_build_object(
                'id',policy.id,
                'version',policy.version,
                'approvalRequestId',policy.approval_request_id,
                'allowedActions',policy.allowed_actions,
                'maxAlertsPerProposal',policy.max_alerts_per_proposal,
                'effectiveAt',policy.effective_at,
                'expiresAt',policy.expires_at,
                'registeredBy',policy.registered_by,
                'registeredAt',policy.registered_at,
                'currentlyEffective',(
                    policy.effective_at<=transaction_timestamp()
                    AND policy.expires_at>transaction_timestamp()
                    AND policy.version=(
                        SELECT max(candidate.version)
                        FROM company_resilience_response_policies candidate
                        WHERE candidate.company_id=policy.company_id
                          AND candidate.effective_at<=transaction_timestamp()
                          AND candidate.expires_at>transaction_timestamp()
                    )
                ),
                'boundedAuthority','operator_alert_only'
            )
            FROM company_resilience_response_policies policy
            WHERE policy.company_id=$1
            ORDER BY policy.version DESC
            LIMIT 100"#,
    )
    .bind(company_id)
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .map(|row| row.0)
    .collect();

    let response_lifecycles = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"SELECT jsonb_build_object(
                'id',proposal.id,
                'status',proposal.status,
                'aggregateVersion',proposal.aggregate_version,
                'sourceSnapshotId',proposal.source_snapshot_id,
                'sourceEvidenceAsOf',proposal.source_evidence_as_of,
                'title',proposal.title,
                'rationale',proposal.rationale,
                'expectedEffect',proposal.expected_effect,
                'rollbackCriterion',proposal.rollback_criterion,
                'observationWindow',proposal.observation_window,
                'boundedActions',proposal.bounded_actions,
                'executionMode',proposal.execution_mode,
                'proposedBy',proposal.proposed_by,
                'verifiedBy',proposal.verified_by,
                'decidedBy',proposal.decided_by,
                'activatedBy',proposal.activated_by,
                'proposedAt',proposal.proposed_at,
                'verifiedAt',proposal.verified_at,
                'decidedAt',proposal.decided_at,
                'activatedAt',proposal.activated_at,
                'measuredAt',proposal.measured_at,
                'actionReceipts',COALESCE((
                    SELECT jsonb_agg(jsonb_build_object(
                        'id',receipt.id,
                        'policyId',receipt.policy_id,
                        'policyVersion',receipt.policy_version,
                        'action',receipt.action,
                        'result',receipt.result,
                        'details',receipt.details,
                        'actor',receipt.actor,
                        'executionAuthorityCreated',receipt.execution_authority_created,
                        'createdAt',receipt.created_at
                    ) ORDER BY receipt.created_at,receipt.id)
                    FROM company_resilience_response_action_receipts receipt
                    WHERE receipt.company_id=proposal.company_id
                      AND receipt.proposal_id=proposal.id
                ),'[]'::jsonb),
                'operatorAlerts',COALESCE((
                    SELECT jsonb_agg(jsonb_build_object(
                        'id',alert.id,
                        'actionReceiptId',alert.action_receipt_id,
                        'action',alert.action,
                        'severity',alert.severity,
                        'title',alert.title,
                        'body',alert.body,
                        'evidence',alert.evidence,
                        'createdAt',alert.created_at,
                        'visibleUntil',alert.visible_until
                    ) ORDER BY alert.created_at,alert.id)
                    FROM company_resilience_operator_alerts alert
                    WHERE alert.company_id=proposal.company_id
                      AND alert.proposal_id=proposal.id
                ),'[]'::jsonb),
                'events',COALESCE((
                    SELECT jsonb_agg(jsonb_build_object(
                        'id',event.id,
                        'version',event.aggregate_version,
                        'eventType',event.event_type,
                        'fromStatus',event.from_status,
                        'toStatus',event.to_status,
                        'actor',event.actor,
                        'reason',event.reason,
                        'payload',event.payload,
                        'createdAt',event.created_at
                    ) ORDER BY event.aggregate_version)
                    FROM company_resilience_response_events event
                    WHERE event.company_id=proposal.company_id
                      AND event.proposal_id=proposal.id
                ),'[]'::jsonb),
                'measurements',COALESCE((
                    SELECT jsonb_agg(jsonb_build_object(
                        'id',measurement.id,
                        'snapshotId',measurement.snapshot_id,
                        'evidenceAsOf',measurement.evidence_as_of,
                        'measures',measurement.measures,
                        'rollbackCriterionMet',measurement.rollback_criterion_met,
                        'conclusion',measurement.conclusion,
                        'actor',measurement.actor,
                        'recordedAt',measurement.recorded_at
                    ) ORDER BY measurement.evidence_as_of)
                    FROM company_resilience_control_measurements measurement
                    WHERE measurement.company_id=proposal.company_id
                      AND measurement.proposal_id=proposal.id
                ),'[]'::jsonb)
            )
            FROM company_resilience_response_proposals proposal
            WHERE proposal.company_id=$1
            ORDER BY proposal.updated_at DESC,proposal.id
            LIMIT 100"#,
    )
    .bind(company_id)
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .map(|row| row.0)
    .collect();

    let output_attributions = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"SELECT jsonb_build_object(
                'id',output.id,
                'outputKind',output.output_kind,
                'outputRef',output.output_ref,
                'taskId',output.task_id,
                'runId',output.run_id,
                'evidenceAsOf',output.evidence_as_of,
                'evidence',output.evidence,
                'recordedAt',output.recorded_at,
                'resources',COALESCE((
                    SELECT jsonb_agg(jsonb_build_object(
                        'kind',resource.resource_kind,
                        'ref',resource.resource_ref,
                        'quantity',resource.quantity,
                        'unit',resource.unit,
                        'evidenceRef',resource.evidence_ref,
                        'details',resource.details
                    ) ORDER BY resource.resource_kind,resource.resource_ref)
                    FROM company_output_resource_attributions resource
                    WHERE resource.company_id=output.company_id
                      AND resource.output_attribution_id=output.id
                ),'[]'::jsonb),
                'valueAttributions',COALESCE((
                    SELECT jsonb_agg(jsonb_build_object(
                        'valueEventId',value_link.value_event_id,
                        'note',value_link.attribution_note
                    ) ORDER BY value_link.value_event_id)
                    FROM company_output_value_attributions value_link
                    WHERE value_link.company_id=output.company_id
                      AND value_link.output_attribution_id=output.id
                ),'[]'::jsonb)
            )
            FROM company_output_attributions output
            WHERE output.company_id=$1
            ORDER BY output.evidence_as_of DESC,output.recorded_at DESC,output.id
            LIMIT 100"#,
    )
    .bind(company_id)
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .map(|row| row.0)
    .collect();

    let stream_heads = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"SELECT jsonb_build_object(
            'providerObservationSnapshots',jsonb_build_object(
                'count',(SELECT count(*) FROM company_provider_observation_snapshots WHERE company_id=$1),
                'latestAt',(SELECT max(recorded_at) FROM company_provider_observation_snapshots WHERE company_id=$1)
            ),
            'thresholdCrossings',jsonb_build_object(
                'count',(SELECT count(*) FROM company_threshold_crossing_events WHERE company_id=$1),
                'latestAt',(SELECT max(recorded_at) FROM company_threshold_crossing_events WHERE company_id=$1)
            ),
            'overshootDetectorPolicies',jsonb_build_object(
                'count',(SELECT count(*) FROM company_overshoot_detector_policies WHERE company_id=$1),
                'latestAt',(SELECT max(registered_at) FROM company_overshoot_detector_policies WHERE company_id=$1)
            ),
            'overshootDetectorEvaluations',jsonb_build_object(
                'count',(SELECT count(*) FROM company_overshoot_detector_state WHERE company_id=$1),
                'latestAt',(SELECT max(last_evaluated_at) FROM company_overshoot_detector_state WHERE company_id=$1)
            ),
            'responseEvents',jsonb_build_object(
                'count',(SELECT count(*) FROM company_resilience_response_events WHERE company_id=$1),
                'latestAt',(SELECT max(created_at) FROM company_resilience_response_events WHERE company_id=$1)
            ),
            'outputAttributions',jsonb_build_object(
                'count',(SELECT count(*) FROM company_output_attributions WHERE company_id=$1),
                'latestAt',(SELECT max(recorded_at) FROM company_output_attributions WHERE company_id=$1)
            ),
            'responsePolicies',jsonb_build_object(
                'count',(SELECT count(*) FROM company_resilience_response_policies WHERE company_id=$1),
                'latestAt',(SELECT max(registered_at) FROM company_resilience_response_policies WHERE company_id=$1)
            ),
            'responseActions',jsonb_build_object(
                'count',(SELECT count(*) FROM company_resilience_response_action_receipts WHERE company_id=$1),
                'latestAt',(SELECT max(created_at) FROM company_resilience_response_action_receipts WHERE company_id=$1)
            ),
            'operatorAlerts',jsonb_build_object(
                'count',(SELECT count(*) FROM company_resilience_operator_alerts WHERE company_id=$1),
                'latestAt',(SELECT max(created_at) FROM company_resilience_operator_alerts WHERE company_id=$1)
            )
        )"#,
    )
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await?
    .0;

    Ok(DurableDynamicsRecords {
        provider_snapshot,
        threshold_crossings,
        latest_threshold_crossings,
        overshoot_detector_policies,
        response_policies,
        response_lifecycles,
        output_attributions,
        stream_heads,
    })
}

pub(super) async fn load_threshold_page(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    cursor: Option<Uuid>,
    requested_limit: Option<i64>,
) -> Result<ThresholdCrossingPage, sqlx::Error> {
    let limit = requested_limit
        .unwrap_or(100)
        .clamp(1, MAX_THRESHOLD_PAGE_SIZE);
    if let Some(cursor) = cursor {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM company_threshold_crossing_events WHERE company_id=$1 AND id=$2)",
        )
        .bind(company_id)
        .bind(cursor)
        .fetch_one(&mut **tx)
        .await?;
        if !exists {
            return Err(sqlx::Error::RowNotFound);
        }
    }
    let mut rows = sqlx::query_as::<_, (Uuid, SqlxJson<Value>)>(
        r#"SELECT event.id,jsonb_build_object(
                'id',event.id,
                'snapshotId',event.snapshot_id,
                'owner',event.threshold_owner,
                'key',event.threshold_key,
                'version',event.threshold_version,
                'metric',event.metric,
                'boundarySemantics',event.boundary_semantics,
                'observedValue',event.observed_value,
                'boundaryValue',event.boundary_value,
                'distance',CASE event.boundary_semantics->>'operator'
                    WHEN '<=' THEN event.boundary_value-event.observed_value
                    ELSE event.observed_value-event.boundary_value
                END,
                'crossing',event.crossing,
                'affectedTransition',event.affected_transition,
                'failureBehavior',event.failure_behavior,
                'source',event.source,
                'evidenceAsOf',event.evidence_as_of,
                'recordedAt',event.recorded_at
            )
            FROM company_threshold_crossing_events event
            WHERE event.company_id=$1
              AND ($2::uuid IS NULL OR (event.evidence_as_of,event.recorded_at,event.id) < (
                    SELECT anchor.evidence_as_of,anchor.recorded_at,anchor.id
                    FROM company_threshold_crossing_events anchor
                    WHERE anchor.company_id=$1 AND anchor.id=$2
              ))
            ORDER BY event.evidence_as_of DESC,event.recorded_at DESC,event.id DESC
            LIMIT $3"#,
    )
    .bind(company_id)
    .bind(cursor)
    .bind(limit + 1)
    .fetch_all(&mut **tx)
    .await?;
    let has_more = rows.len() as i64 > limit;
    if has_more {
        rows.pop();
    }
    let next_cursor = has_more.then(|| rows.last().map(|(id, _)| *id)).flatten();
    let total_count: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM company_threshold_crossing_events WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(ThresholdCrossingPage {
        crossings: rows.into_iter().map(|(_, value)| value.0).collect(),
        total_count,
        next_cursor,
    })
}

pub(super) fn threshold_page(page: ThresholdCrossingPage) -> Value {
    json!({
        "schema":"company_threshold_crossing_history.v1",
        "appendOnly":true,
        "storageComplete":true,
        "retrieval":"keyset_cursor",
        "ordering":"evidence_time_descending_then_record_time_then_id",
        "totalCount":page.total_count,
        "returnedCount":page.crossings.len(),
        "nextCursor":page.next_cursor,
        "pageComplete":page.next_cursor.is_none(),
        "authority":"projected_from_threshold_owners",
        "crossings":page.crossings
    })
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ThresholdCrossingPageQuery {
    cursor: Option<Uuid>,
    limit: Option<i64>,
}

async fn threshold_crossing_history(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(query): Query<ThresholdCrossingPageQuery>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    if query
        .limit
        .is_some_and(|limit| !(1..=MAX_THRESHOLD_PAGE_SIZE).contains(&limit))
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"limit must be between 1 and 200"})),
        ));
    }
    let Some(pool) = st.company_db_read_only.as_ref() else {
        return Err(no_db());
    };
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db_err("begin threshold history page", error))?;
    crate::company_os::http_ops::require_company_read_principal_tx(&mut tx, company_id, &headers)
        .await?;
    let page = match load_threshold_page(&mut tx, company_id, query.cursor, query.limit).await {
        Ok(page) => page,
        Err(sqlx::Error::RowNotFound) => {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"threshold history cursor does not exist in this company"})),
            ));
        }
        Err(error) => return Err(db_err("load threshold history page", error)),
    };
    tx.commit()
        .await
        .map_err(|error| db_err("commit threshold history page", error))?;
    Ok(Json(threshold_page(page)))
}

pub(super) fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/intelligence/resilience/threshold-crossings",
        get(threshold_crossing_history),
    )
}

pub(super) fn provider_snapshot(records: &DurableDynamicsRecords) -> Value {
    records.provider_snapshot.clone().unwrap_or_else(|| {
        json!({
            "schema":"company_provider_observation_snapshot.v1",
            "status":"unknown",
            "reason":"no_complete_durable_provider_snapshot"
        })
    })
}

pub(super) fn provider_snapshot_evidence(records: &DurableDynamicsRecords) -> Option<&Value> {
    records.provider_snapshot.as_ref()
}

pub(super) fn latest_threshold_crossing<'a>(
    records: &'a DurableDynamicsRecords,
    threshold_owner: &str,
    threshold_key: &str,
    threshold_version: &str,
) -> Option<&'a Value> {
    records.latest_threshold_crossings.iter().find(|crossing| {
        crossing.get("owner").and_then(Value::as_str) == Some(threshold_owner)
            && crossing.get("key").and_then(Value::as_str) == Some(threshold_key)
            && crossing.get("version").and_then(Value::as_str) == Some(threshold_version)
    })
}

pub(super) fn provider_health(records: &DurableDynamicsRecords) -> &'static str {
    let Some(observations) = records
        .provider_snapshot
        .as_ref()
        .and_then(|snapshot| snapshot.get("observations"))
        .and_then(Value::as_array)
    else {
        return "unknown";
    };
    if observations
        .iter()
        .any(|row| row.get("health").and_then(Value::as_str) == Some("unavailable"))
    {
        return "unavailable";
    }
    if observations
        .iter()
        .any(|row| row.get("health").and_then(Value::as_str) == Some("degraded"))
    {
        return "degraded";
    }
    if observations
        .iter()
        .any(|row| row.get("health").and_then(Value::as_str) == Some("stressed"))
    {
        return "stressed";
    }
    if !observations.is_empty()
        && observations
            .iter()
            .all(|row| row.get("health").and_then(Value::as_str) == Some("healthy"))
    {
        return "healthy";
    }
    "unknown"
}

pub(super) fn threshold_history(records: &DurableDynamicsRecords) -> Value {
    let total = records
        .stream_heads
        .pointer("/thresholdCrossings/count")
        .and_then(Value::as_i64)
        .unwrap_or(records.threshold_crossings.len() as i64);
    let next_cursor = (total as usize > records.threshold_crossings.len())
        .then(|| records.threshold_crossings.last())
        .flatten()
        .and_then(|crossing| crossing.get("id"))
        .and_then(Value::as_str)
        .and_then(|id| Uuid::parse_str(id).ok());
    json!({
        "schema":"company_threshold_crossing_history.v1",
        "appendOnly":true,
        "storageComplete":true,
        "totalCount":total,
        "returnedCount":records.threshold_crossings.len(),
        "pageComplete":total as usize<=records.threshold_crossings.len(),
        "nextCursor":next_cursor,
        "retrieval":"GET /api/company/companies/:company_id/intelligence/resilience/threshold-crossings?cursor=:event_id",
        "ordering":"evidence_time_descending_then_record_time_then_id",
        "authority":"projected_from_threshold_owners",
        "crossings":records.threshold_crossings
    })
}

pub(super) fn response_lifecycles(records: &DurableDynamicsRecords) -> Value {
    json!({
        "schema":"company_resilience_response_lifecycles.v1",
        "activationMode":"independently_approved_policy_bounded_operator_alerts",
        "executableEffects":["operator_alert_only"],
        "createsExecutionAuthority":false,
        "policies":records.response_policies,
        "lifecycles":records.response_lifecycles
    })
}

pub(super) fn overshoot_detectors(records: &DurableDynamicsRecords) -> Value {
    json!({
        "schema":"company_overshoot_detector_registry.v1",
        "governance":"independently_approved_versioned_policy",
        "authority":"evidence_only_observation",
        "opensEpisodeStatus":"observed",
        "canConfirmEpisode":false,
        "changesExecution":false,
        "policies":records.overshoot_detector_policies
    })
}

pub(super) fn output_attributions(records: &DurableDynamicsRecords) -> Value {
    json!({
        "schema":"company_output_resource_value_attribution.v1",
        "appendOnly":true,
        "sourceLedgersRemainAuthoritative":true,
        "outputs":records.output_attributions
    })
}

pub(super) fn stream_heads(records: &DurableDynamicsRecords) -> &Value {
    &records.stream_heads
}

#[cfg(test)]
pub(super) fn test_empty() -> DurableDynamicsRecords {
    DurableDynamicsRecords {
        provider_snapshot: None,
        threshold_crossings: Vec::new(),
        latest_threshold_crossings: Vec::new(),
        overshoot_detector_policies: Vec::new(),
        response_policies: Vec::new(),
        response_lifecycles: Vec::new(),
        output_attributions: Vec::new(),
        stream_heads: json!({}),
    }
}

#[cfg(test)]
pub(super) fn test_provider(health: &str) -> DurableDynamicsRecords {
    DurableDynamicsRecords {
        provider_snapshot: Some(json!({
            "schema":"company_provider_observation_snapshot.v1",
            "snapshotId":Uuid::new_v4(),
            "evidenceAsOf":Utc::now(),
            "observations":[{"providerKey":"test-provider","health":health,"quota":null,"details":{}}]
        })),
        ..test_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::PgPool;
    use std::collections::HashSet;

    #[sqlx::test(migrations = "./migrations")]
    async fn threshold_history_is_completely_retrievable_without_overlap(pool: PgPool) {
        let company_id = Uuid::new_v4();
        sqlx::query("INSERT INTO companies(id,slug,display_name) VALUES($1,$2,'Threshold pages')")
            .bind(company_id)
            .bind(format!("threshold-pages-{company_id}"))
            .execute(&pool)
            .await
            .expect("insert company");
        sqlx::query(
            r#"INSERT INTO company_threshold_crossing_events(
                 company_id,snapshot_id,threshold_owner,threshold_key,threshold_version,
                 metric,boundary_semantics,observed_value,boundary_value,crossing,
                 affected_transition,failure_behavior,source,evidence_as_of,actor,
                 idempotency_key,request_payload
               )
               SELECT $1,gen_random_uuid(),'test-owner',format('threshold-%s',series),'v1',
                      'test.metric','{"operator":">="}'::jsonb,series::float8,100::float8,
                      CASE WHEN series>=100 THEN 'entered' ELSE 'exited' END,
                      'test-transition','advisory','test-producer',
                      transaction_timestamp()-make_interval(secs=>series),
                      'test-producer',format('threshold-page-%s',series),'{}'::jsonb
                 FROM generate_series(1,205) series"#,
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("insert threshold history");
        sqlx::query(
            r#"INSERT INTO company_threshold_crossing_events(
                 company_id,snapshot_id,threshold_owner,threshold_key,threshold_version,
                 metric,boundary_semantics,observed_value,boundary_value,crossing,
                 affected_transition,failure_behavior,source,evidence_as_of,actor,
                 idempotency_key,request_payload
               ) VALUES($1,gen_random_uuid(),'test-owner','old-but-active','v-current',
                        'test.metric','{"operator":"<="}',1,2,'entered','test-transition',
                        'advisory','test-producer',transaction_timestamp()-interval '1000 seconds',
                        'test-producer','threshold-page-old-active','{}')"#,
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("insert old active threshold crossing");

        let mut tx =
            company_os_core::database::begin_read_only_tenant_transaction(&pool, company_id)
                .await
                .expect("begin latest crossing read");
        let records = load(&mut tx, company_id)
            .await
            .expect("load resilience records");
        tx.commit().await.expect("commit latest crossing read");
        assert_eq!(records.threshold_crossings.len(), 200);
        let old_active = latest_threshold_crossing(
            &records,
            "test-owner",
            "old-but-active",
            "v-current",
        )
            .expect("registry lookup must not be truncated by the recent history page");
        assert_eq!(old_active["distance"], 1.0);

        let mut cursor = None;
        let mut ids = HashSet::new();
        let mut page_sizes = Vec::new();
        loop {
            let mut tx =
                company_os_core::database::begin_read_only_tenant_transaction(&pool, company_id)
                    .await
                    .expect("begin threshold page read");
            let page = load_threshold_page(&mut tx, company_id, cursor, Some(80))
                .await
                .expect("load threshold page");
            tx.commit().await.expect("commit threshold page read");
            assert_eq!(page.total_count, 206);
            page_sizes.push(page.crossings.len());
            for crossing in page.crossings {
                let id = crossing["id"].as_str().expect("crossing id");
                assert!(ids.insert(id.to_owned()), "pages must not overlap");
            }
            cursor = page.next_cursor;
            if cursor.is_none() {
                break;
            }
        }
        assert_eq!(page_sizes, vec![80, 80, 46]);
        assert_eq!(ids.len(), 206);

        let mut tx =
            company_os_core::database::begin_read_only_tenant_transaction(&pool, company_id)
                .await
                .expect("begin invalid cursor read");
        assert!(matches!(
            load_threshold_page(&mut tx, company_id, Some(Uuid::new_v4()), Some(10)).await,
            Err(sqlx::Error::RowNotFound)
        ));
    }
}
