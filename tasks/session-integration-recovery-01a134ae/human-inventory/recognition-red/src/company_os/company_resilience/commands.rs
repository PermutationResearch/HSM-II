use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, Postgres, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::ApiError;
use crate::company_os::{db_err, no_db};

const SCOPE: &str = crate::company_os::work_package_governance::SCOPE_POLICY;

async fn approval_has_authorized_human_decider_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    approval_id: Uuid,
    decided_by: Option<&str>,
    expected_action_type: &str,
) -> Result<bool, sqlx::Error> {
    let Some(decided_by) = decided_by else {
        return Ok(false);
    };
    let receipt: Option<SqlxJson<Value>> = sqlx::query_scalar(
        r#"SELECT payload FROM governance_events
           WHERE company_id=$1 AND action='company_approval_decision'
             AND subject_type='company_approval_request' AND subject_id=$2 AND actor=$3
           ORDER BY created_at DESC,id DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(approval_id.to_string())
    .bind(decided_by)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(receipt) = receipt.map(|receipt| receipt.0) else {
        return Ok(false);
    };
    let receipt_identity = receipt
        .pointer("/human_authority/human_identity_id")
        .and_then(Value::as_str)
        .and_then(|identity| Uuid::parse_str(identity).ok());
    if receipt.get("approval_request_id").and_then(Value::as_str)
        != Some(approval_id.to_string().as_str())
        || receipt.get("action_type").and_then(Value::as_str) != Some(expected_action_type)
        || receipt.get("decision").and_then(Value::as_str) != Some("approve")
        || receipt.get("effect_class").and_then(Value::as_str)
            != Some(crate::company_os::approval_decisions::RESILIENCE_EFFECT_CLASS)
    {
        return Ok(false);
    }
    let authority =
        crate::company_os::tool_call_approvals::approval_decider_authority_from_receipt_tx(
            tx,
            company_id,
            approval_id,
            decided_by,
        )
        .await?;
    // Re-derive the authority at activation: the decider must still hold it
    // now, with the same human identity the decision receipt recorded.
    Ok(authority.is_some_and(|authority| {
        Some(authority.human_identity_id) == receipt_identity
            && crate::company_os::agent_oversight::effect_authority_refusal(
                crate::company_os::approval_decisions::RESILIENCE_EFFECT_CLASS,
                &authority.role,
                "activating a resilience policy",
            )
            .is_none()
    }))
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "command", rename_all = "snake_case")]
enum ResilienceCommand {
    RecordEpisodeTransition(EpisodeTransition),
    RecordProviderSnapshot(ProviderSnapshot),
    RecordThresholdCrossing(ThresholdCrossing),
    RecordOutputAttribution(OutputAttribution),
    RegisterOvershootDetectorPolicy(OvershootDetectorPolicyRegistration),
    RegisterResponsePolicy(ResponsePolicyRegistration),
    ProposeResponse(ResponseProposal),
    TransitionResponse(ResponseTransition),
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct EpisodeTransition {
    episode_id: Uuid,
    transition: String,
    expected_version: i64,
    kind: String,
    evidence_as_of: DateTime<Utc>,
    evidence_snapshot: Value,
    prior_regime: Option<String>,
    new_regime: Option<String>,
    #[serde(default)]
    affected_capabilities: Vec<String>,
    attractor_definition_id: Option<Uuid>,
    attractor_configuration_version: Option<i64>,
    minimum_operating_set_definition_id: Option<Uuid>,
    minimum_operating_set_configuration_version: Option<i64>,
    #[serde(default = "empty_object")]
    details: Value,
    reason: String,
    idempotency_key: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProviderSnapshot {
    snapshot_id: Uuid,
    evidence_as_of: DateTime<Utc>,
    source: String,
    observations: Vec<ProviderObservation>,
    idempotency_key: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProviderObservation {
    provider_key: String,
    health: String,
    quota: Option<Value>,
    #[serde(default = "empty_object")]
    details: Value,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ThresholdCrossing {
    snapshot_id: Uuid,
    threshold_owner: String,
    threshold_key: String,
    threshold_version: String,
    metric: String,
    boundary_semantics: Value,
    observed_value: f64,
    boundary_value: f64,
    crossing: String,
    affected_transition: String,
    failure_behavior: String,
    source: String,
    evidence_as_of: DateTime<Utc>,
    idempotency_key: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OutputAttribution {
    output_kind: String,
    output_ref: String,
    task_id: Option<Uuid>,
    run_id: Option<Uuid>,
    evidence_as_of: DateTime<Utc>,
    evidence: Value,
    resources: Vec<ResourceAttribution>,
    #[serde(default)]
    values: Vec<ValueAttribution>,
    idempotency_key: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ResourceAttribution {
    resource_kind: String,
    resource_ref: String,
    quantity: Option<f64>,
    unit: Option<String>,
    evidence_ref: String,
    #[serde(default = "empty_object")]
    details: Value,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ValueAttribution {
    value_event_id: Uuid,
    attribution_note: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OvershootDetectorCondition {
    id: String,
    evidence_source: String,
    metric: String,
    operator: String,
    boundary: f64,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OvershootDetectorPolicyRegistration {
    policy_id: Uuid,
    detector_key: String,
    version: i64,
    name: String,
    approval_request_id: Uuid,
    affected_capacity_dimensions: Vec<String>,
    conditions: Vec<OvershootDetectorCondition>,
    persistence_seconds: i64,
    sample_interval_seconds: i64,
    freshness_seconds: i64,
    cooldown_seconds: i64,
    max_open_episodes: i32,
    missing_evidence_behavior: String,
    resolution_conditions: Vec<OvershootDetectorCondition>,
    effective_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    idempotency_key: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ResponsePolicyRegistration {
    policy_id: Uuid,
    version: i64,
    approval_request_id: Uuid,
    allowed_actions: Vec<String>,
    max_alerts_per_proposal: i32,
    effective_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    idempotency_key: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ResponseProposal {
    proposal_id: Uuid,
    source_snapshot_id: Uuid,
    source_evidence_as_of: DateTime<Utc>,
    title: String,
    rationale: String,
    expected_effect: Value,
    rollback_criterion: Value,
    observation_window: Value,
    bounded_actions: Vec<String>,
    idempotency_key: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ResponseTransition {
    proposal_id: Uuid,
    expected_version: i64,
    transition: String,
    reason: String,
    #[serde(default = "empty_object")]
    payload: Value,
    measurement: Option<ControlMeasurement>,
    idempotency_key: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ControlMeasurement {
    snapshot_id: Uuid,
    evidence_as_of: DateTime<Utc>,
    measures: Value,
    rollback_criterion_met: bool,
    conclusion: String,
}

fn empty_object() -> Value {
    json!({})
}

fn require_text(value: &str, field: &str) -> Result<String, ApiError> {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > 500 {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":format!("{field} must contain 1..500 characters")})),
        ));
    }
    Ok(value.to_string())
}

fn require_object(value: &Value, field: &str) -> Result<(), ApiError> {
    if !value.is_object() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":format!("{field} must be an object")})),
        ));
    }
    Ok(())
}

/// Manual threshold crossings are read back by `thresholds::append_observation`
/// to compute the prior side/distance for the same owner/key/version as
/// authoritative crossings, and `records.rs` derives `distance` from this same
/// field. Accepting an object with no valid `operator` lets a typo (e.g.
/// `comparator`) pass validation, then either silently sign-invert the
/// reported distance or abort reconciliation with a `Protocol` error the next
/// time that key is observed.
fn require_threshold_operator(boundary_semantics: &Value) -> Result<(), ApiError> {
    let operator = boundary_semantics.get("operator").and_then(Value::as_str);
    match operator.map(super::threshold_semantics::ComparisonOperator::parse) {
        Some(Ok(_)) => Ok(()),
        Some(Err(error)) => Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":format!("boundarySemantics.operator: {error}")})),
        )),
        None => Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"boundarySemantics.operator must be '>=' or '<='"})),
        )),
    }
}

fn require_enum(value: &str, field: &str, allowed: &[&str]) -> Result<(), ApiError> {
    if !allowed.contains(&value.trim()) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":format!("{field} must be one of {}",allowed.join(", "))})),
        ));
    }
    Ok(())
}

fn idempotency_payload<T: Serialize>(actor: &str, request: &T) -> Value {
    json!({"actor":actor,"request":request})
}

fn require_same_request(stored: &Value, requested: &Value) -> Result<(), ApiError> {
    if stored != requested {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"idempotency key is bound to a different resilience request"})),
        ));
    }
    Ok(())
}

/// Compare an approval's JSON number with an integer policy field while
/// accepting equivalent integral float spellings such as `1.0`. Values above
/// the exact-integer range of f64 must use JSON's integer representation so
/// distinct large integers cannot compare equal after rounding.
fn json_integer_equals(value: Option<&Value>, expected: i64) -> bool {
    value.is_some_and(|value| {
        value.as_i64() == Some(expected)
            || value.as_f64().is_some_and(|number| {
                number.is_finite()
                    && number.fract() == 0.0
                    && number.abs() <= 9_007_199_254_740_992.0
                    && expected.unsigned_abs() <= 9_007_199_254_740_992
                    && number == expected as f64
            })
    })
}

/// Map `company_record_resilience_episode_transition`'s client-facing
/// SQLSTATEs to the matching HTTP status instead of collapsing every failure
/// into `db_err`'s generic 500: 40001 is a stale `expectedVersion`, 23514 is
/// an illegal transition or unsupported kind, and 23505 is an idempotency key
/// already bound to a different episode. Anything else still goes to `db_err`.
fn record_episode_db_err(error: sqlx::Error) -> ApiError {
    let code = error
        .as_database_error()
        .and_then(|database| database.code())
        .map(|code| code.into_owned());
    match code.as_deref() {
        Some("40001") => (
            StatusCode::CONFLICT,
            Json(json!({"error":"resilience episode version conflict: expectedVersion is stale"})),
        ),
        Some("23514") => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"invalid resilience episode transition or kind"})),
        ),
        Some("23505") => (
            StatusCode::CONFLICT,
            Json(json!({"error":"idempotency key is already bound to a different resilience episode"})),
        ),
        _ => db_err("record resilience episode", error),
    }
}

async fn record_episode(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    body: EpisodeTransition,
) -> Result<Value, ApiError> {
    require_object(&body.evidence_snapshot, "evidenceSnapshot")?;
    require_object(&body.details, "details")?;
    let reason = require_text(&body.reason, "reason")?;
    let key = require_text(&body.idempotency_key, "idempotencyKey")?;
    let row = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"SELECT company_record_resilience_episode_transition(
            $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18
        )"#,
    )
    .bind(company_id)
    .bind(body.episode_id)
    .bind(body.transition.trim())
    .bind(body.expected_version)
    .bind(body.kind.trim())
    .bind(body.evidence_as_of)
    .bind(SqlxJson(body.evidence_snapshot))
    .bind(body.prior_regime.as_deref())
    .bind(body.new_regime.as_deref())
    .bind(body.affected_capabilities)
    .bind(body.attractor_definition_id)
    .bind(body.attractor_configuration_version)
    .bind(body.minimum_operating_set_definition_id)
    .bind(body.minimum_operating_set_configuration_version)
    .bind(SqlxJson(body.details))
    .bind(actor)
    .bind(reason)
    .bind(key)
    .fetch_one(&mut **tx)
    .await
    .map_err(record_episode_db_err)?;
    Ok(row.0)
}

async fn record_provider_snapshot(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    body: ProviderSnapshot,
) -> Result<Value, ApiError> {
    if body.observations.is_empty() || body.observations.len() > 100 {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"observations must contain 1..100 providers"})),
        ));
    }
    let source = require_text(&body.source, "source")?;
    let key = require_text(&body.idempotency_key, "idempotencyKey")?;
    let request_payload = idempotency_payload(actor, &body);
    let existing: Option<(Uuid, SqlxJson<Value>)> = sqlx::query_as(
        "SELECT snapshot_id,request_payload FROM company_provider_observation_snapshots WHERE company_id=$1 AND idempotency_key=$2",
    )
    .bind(company_id)
    .bind(&key)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| db_err("replay provider snapshot", error))?;
    if let Some((snapshot_id, stored_request)) = existing {
        require_same_request(&stored_request.0, &request_payload)?;
        if snapshot_id != body.snapshot_id {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({"error":"idempotency key belongs to another provider snapshot"})),
            ));
        }
        return Ok(
            json!({"snapshotId":snapshot_id,"idempotent":true,"executionAuthorityCreated":false}),
        );
    }
    let mut provider_keys = std::collections::BTreeSet::new();
    for observation in &body.observations {
        let provider_key = require_text(&observation.provider_key, "providerKey")?;
        if !provider_keys.insert(provider_key) {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"provider keys must be unique within a snapshot"})),
            ));
        }
        require_object(&observation.details, "details")?;
        require_enum(
            &observation.health,
            "health",
            &["healthy", "stressed", "degraded", "unavailable", "unknown"],
        )?;
        if observation
            .quota
            .as_ref()
            .is_some_and(|quota| !quota.is_object())
        {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"quota must be an object when present"})),
            ));
        }
    }
    sqlx::query(
        r#"INSERT INTO company_provider_observation_snapshots(
            snapshot_id,company_id,evidence_as_of,expected_provider_count,source,actor,
            idempotency_key,request_payload
        ) VALUES($1,$2,$3,$4,$5,$6,$7,$8)"#,
    )
    .bind(body.snapshot_id)
    .bind(company_id)
    .bind(body.evidence_as_of)
    .bind(body.observations.len() as i32)
    .bind(source)
    .bind(actor)
    .bind(&key)
    .bind(SqlxJson(request_payload))
    .execute(&mut **tx)
    .await
    .map_err(|error| db_err("record provider snapshot", error))?;
    for (index, observation) in body.observations.into_iter().enumerate() {
        sqlx::query(
            r#"INSERT INTO company_provider_observations(
                company_id,snapshot_id,provider_key,health,quota,source,details,
                evidence_as_of,actor,idempotency_key
            ) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)"#,
        )
        .bind(company_id)
        .bind(body.snapshot_id)
        .bind(observation.provider_key.trim())
        .bind(observation.health.trim())
        .bind(observation.quota.map(SqlxJson))
        .bind(body.source.trim())
        .bind(SqlxJson(observation.details))
        .bind(body.evidence_as_of)
        .bind(actor)
        .bind(format!("{}:provider:{index}", body.snapshot_id))
        .execute(&mut **tx)
        .await
        .map_err(|error| db_err("record provider observation", error))?;
    }
    Ok(
        json!({"snapshotId":body.snapshot_id,"providerCount":provider_keys.len(),"idempotent":false,"executionAuthorityCreated":false}),
    )
}

async fn record_threshold_crossing(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    body: ThresholdCrossing,
) -> Result<Value, ApiError> {
    require_object(&body.boundary_semantics, "boundarySemantics")?;
    require_threshold_operator(&body.boundary_semantics)?;
    require_enum(
        &body.crossing,
        "crossing",
        &["crossed_up", "crossed_down", "entered", "exited"],
    )?;
    require_enum(
        &body.failure_behavior,
        "failureBehavior",
        &["fail_open", "fail_closed", "advisory"],
    )?;
    if !body.observed_value.is_finite() || !body.boundary_value.is_finite() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"threshold values must be finite"})),
        ));
    }
    let key = require_text(&body.idempotency_key, "idempotencyKey")?;
    let request_payload = idempotency_payload(actor, &body);
    let existing: Option<(Uuid, SqlxJson<Value>)> = sqlx::query_as(
        "SELECT id,request_payload FROM company_threshold_crossing_events WHERE company_id=$1 AND idempotency_key=$2",
    )
    .bind(company_id)
    .bind(&key)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| db_err("replay threshold crossing", error))?;
    if let Some((id, stored_request)) = existing {
        require_same_request(&stored_request.0, &request_payload)?;
        return Ok(
            json!({"thresholdCrossingId":id,"idempotent":true,"executionAuthorityCreated":false}),
        );
    }
    let id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_threshold_crossing_events(
            company_id,snapshot_id,threshold_owner,threshold_key,threshold_version,metric,
            boundary_semantics,observed_value,boundary_value,crossing,affected_transition,
            failure_behavior,source,evidence_as_of,actor,idempotency_key,request_payload
        ) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17)
        RETURNING id"#,
    )
    .bind(company_id)
    .bind(body.snapshot_id)
    .bind(body.threshold_owner.trim())
    .bind(body.threshold_key.trim())
    .bind(body.threshold_version.trim())
    .bind(body.metric.trim())
    .bind(SqlxJson(body.boundary_semantics))
    .bind(body.observed_value)
    .bind(body.boundary_value)
    .bind(body.crossing.trim())
    .bind(body.affected_transition.trim())
    .bind(body.failure_behavior.trim())
    .bind(body.source.trim())
    .bind(body.evidence_as_of)
    .bind(actor)
    .bind(key)
    .bind(SqlxJson(request_payload))
    .fetch_one(&mut **tx)
    .await
    .map_err(|error| db_err("record threshold crossing", error))?;
    Ok(json!({"thresholdCrossingId":id,"idempotent":false,"executionAuthorityCreated":false}))
}

async fn record_output_attribution(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    body: OutputAttribution,
) -> Result<Value, ApiError> {
    if body.task_id.is_none() && body.run_id.is_none() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"taskId or runId is required"})),
        ));
    }
    if body.resources.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"at least one resource attribution is required"})),
        ));
    }
    require_object(&body.evidence, "evidence")?;
    let key = require_text(&body.idempotency_key, "idempotencyKey")?;
    let request_payload = idempotency_payload(actor, &body);
    let existing: Option<(Uuid, SqlxJson<Value>)> = sqlx::query_as(
        "SELECT id,request_payload FROM company_output_attributions WHERE company_id=$1 AND idempotency_key=$2",
    )
    .bind(company_id)
    .bind(&key)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| db_err("replay output attribution", error))?;
    if let Some((id, stored_request)) = existing {
        require_same_request(&stored_request.0, &request_payload)?;
        return Ok(
            json!({"outputAttributionId":id,"idempotent":true,"executionAuthorityCreated":false}),
        );
    }
    let id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_output_attributions(
            company_id,output_kind,output_ref,task_id,run_id,evidence_as_of,evidence,actor,
            idempotency_key,request_payload
        ) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) RETURNING id"#,
    )
    .bind(company_id)
    .bind(body.output_kind.trim())
    .bind(body.output_ref.trim())
    .bind(body.task_id)
    .bind(body.run_id)
    .bind(body.evidence_as_of)
    .bind(SqlxJson(body.evidence))
    .bind(actor)
    .bind(&key)
    .bind(SqlxJson(request_payload))
    .fetch_one(&mut **tx)
    .await
    .map_err(|error| db_err("record output attribution", error))?;
    for resource in body.resources {
        require_object(&resource.details, "resource.details")?;
        require_enum(
            &resource.resource_kind,
            "resourceKind",
            &[
                "agent", "tool", "provider", "model", "skill", "human", "memory", "money", "time",
                "quota", "artifact",
            ],
        )?;
        if resource
            .quantity
            .is_some_and(|quantity| !quantity.is_finite() || quantity < 0.0)
        {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"resource quantity must be finite and nonnegative"})),
            ));
        }
        sqlx::query(
            r#"INSERT INTO company_output_resource_attributions(
                company_id,output_attribution_id,resource_kind,resource_ref,quantity,unit,evidence_ref,details
            ) VALUES($1,$2,$3,$4,$5,$6,$7,$8)"#,
        ).bind(company_id).bind(id).bind(resource.resource_kind.trim()).bind(resource.resource_ref.trim())
          .bind(resource.quantity).bind(resource.unit.as_deref()).bind(resource.evidence_ref.trim())
          .bind(SqlxJson(resource.details)).execute(&mut **tx).await
          .map_err(|error| db_err("record output resource attribution", error))?;
    }
    for value in body.values {
        sqlx::query(
            r#"INSERT INTO company_output_value_attributions(
                company_id,output_attribution_id,value_event_id,attribution_note
            ) VALUES($1,$2,$3,$4)"#,
        )
        .bind(company_id)
        .bind(id)
        .bind(value.value_event_id)
        .bind(value.attribution_note.trim())
        .execute(&mut **tx)
        .await
        .map_err(|error| db_err("record output value attribution", error))?;
    }
    Ok(json!({"outputAttributionId":id,"idempotent":false,"executionAuthorityCreated":false}))
}

async fn propose_response(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    body: ResponseProposal,
) -> Result<Value, ApiError> {
    require_object(&body.expected_effect, "expectedEffect")?;
    require_object(&body.rollback_criterion, "rollbackCriterion")?;
    require_object(&body.observation_window, "observationWindow")?;
    let key = require_text(&body.idempotency_key, "idempotencyKey")?;
    let allowed_actions = [
        "notify_operator",
        "request_human_review",
        "recommend_admission_pause",
        "recommend_budget_hold",
        "recommend_provider_failover",
    ];
    if body.bounded_actions.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"boundedActions must not be empty"})),
        ));
    }
    let mut unique_actions = std::collections::BTreeSet::new();
    let mut bounded_actions = Vec::with_capacity(body.bounded_actions.len());
    for action in &body.bounded_actions {
        require_enum(action, "boundedActions", &allowed_actions)?;
        let trimmed = action.trim().to_string();
        if !unique_actions.insert(trimmed.clone()) {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"boundedActions must be unique"})),
            ));
        }
        bounded_actions.push(trimmed);
    }
    let request_payload = idempotency_payload(actor, &body);
    let existing: Option<(Uuid, String, SqlxJson<Value>)> = sqlx::query_as(
        "SELECT id,status,request_payload FROM company_resilience_response_proposals WHERE company_id=$1 AND idempotency_key=$2",
    ).bind(company_id).bind(&key).fetch_optional(&mut **tx).await
      .map_err(|error| db_err("replay resilience response proposal", error))?;
    if let Some((id, status, stored_request)) = existing {
        require_same_request(&stored_request.0, &request_payload)?;
        if id != body.proposal_id {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({"error":"idempotency key belongs to another response proposal"})),
            ));
        }
        return Ok(
            json!({"proposalId":id,"status":status,"idempotent":true,"executionAuthorityCreated":false}),
        );
    }
    sqlx::query(
        r#"INSERT INTO company_resilience_response_proposals(
            id,company_id,source_snapshot_id,source_evidence_as_of,title,rationale,
            expected_effect,rollback_criterion,observation_window,bounded_actions,
            proposed_by,idempotency_key,request_payload
        ) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13)"#,
    )
    .bind(body.proposal_id)
    .bind(company_id)
    .bind(body.source_snapshot_id)
    .bind(body.source_evidence_as_of)
    .bind(body.title.trim())
    .bind(body.rationale.trim())
    .bind(SqlxJson(body.expected_effect))
    .bind(SqlxJson(body.rollback_criterion))
    .bind(SqlxJson(body.observation_window))
    .bind(SqlxJson(bounded_actions))
    .bind(actor)
    .bind(&key)
    .bind(SqlxJson(request_payload.clone()))
    .execute(&mut **tx)
    .await
    .map_err(|error| db_err("record resilience response proposal", error))?;
    sqlx::query(
        r#"INSERT INTO company_resilience_response_events(
            company_id,proposal_id,aggregate_version,event_type,from_status,to_status,
            actor,reason,payload,idempotency_key,request_payload
        ) VALUES($1,$2,1,'proposed',NULL,'proposed',$3,$4,'{}'::jsonb,$5,$6)"#,
    )
    .bind(company_id)
    .bind(body.proposal_id)
    .bind(actor)
    .bind(body.rationale.trim())
    .bind(format!("{}:proposed", body.proposal_id))
    .bind(SqlxJson(request_payload))
    .execute(&mut **tx)
    .await
    .map_err(|error| db_err("record resilience response proposal event", error))?;
    Ok(
        json!({"proposalId":body.proposal_id,"status":"proposed","activationMode":"record_only","executionAuthorityCreated":false}),
    )
}

fn validate_detector_conditions(
    conditions: &mut [OvershootDetectorCondition],
    field: &str,
) -> Result<(), ApiError> {
    if conditions.is_empty() || conditions.len() > 10 {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":format!("{field} must contain 1..10 conditions")})),
        ));
    }
    let mut ids = std::collections::BTreeSet::new();
    for condition in conditions {
        condition.id = require_text(&condition.id, &format!("{field}.id"))?;
        condition.evidence_source = require_text(
            &condition.evidence_source,
            &format!("{field}.evidenceSource"),
        )?;
        condition.metric = require_text(&condition.metric, &format!("{field}.metric"))?;
        condition.operator = condition.operator.trim().to_string();
        require_enum(
            &condition.operator,
            &format!("{field}.operator"),
            &["gte", "lte"],
        )?;
        if !super::definitions::is_measurable_metric(&condition.metric)
            || super::detector::canonical_metric_source(&condition.metric)
                != Some(condition.evidence_source.as_str())
            || !condition.boundary.is_finite()
        {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error":format!("{field} condition {} requires a catalog metric and finite boundary",condition.id)
                })),
            ));
        }
        if !ids.insert(condition.id.clone()) {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":format!("{field} condition ids must be unique")})),
            ));
        }
    }
    Ok(())
}

async fn register_overshoot_detector_policy(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    mut body: OvershootDetectorPolicyRegistration,
) -> Result<Value, ApiError> {
    let key = require_text(&body.idempotency_key, "idempotencyKey")?;
    body.detector_key = require_text(&body.detector_key, "detectorKey")?;
    body.name = require_text(&body.name, "name")?;
    validate_detector_conditions(&mut body.conditions, "conditions")?;
    validate_detector_conditions(&mut body.resolution_conditions, "resolutionConditions")?;
    if body.policy_id.is_nil()
        || body.version <= 0
        || body.affected_capacity_dimensions.is_empty()
        || body.affected_capacity_dimensions.len() > 8
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(
                json!({"error":"policy identity, version, and 1..8 capacity dimensions are required"}),
            ),
        ));
    }
    let mut dimensions = std::collections::BTreeSet::new();
    for dimension in &mut body.affected_capacity_dimensions {
        *dimension = require_text(dimension, "affectedCapacityDimensions")?;
        if !dimensions.insert(dimension.clone()) {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"affectedCapacityDimensions must be unique"})),
            ));
        }
    }
    if body.missing_evidence_behavior != "do_not_open"
        || !(15..=86_400).contains(&body.sample_interval_seconds)
        || !(body.sample_interval_seconds..=2_592_000).contains(&body.persistence_seconds)
        || !(body.sample_interval_seconds..=604_800).contains(&body.freshness_seconds)
        || !(body.sample_interval_seconds..=7_776_000).contains(&body.cooldown_seconds)
        || !(1..=10).contains(&body.max_open_episodes)
        || body.expires_at <= body.effective_at
        || body.expires_at > body.effective_at + chrono::Duration::days(365)
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(
                json!({"error":"detector timing, freshness, cooldown, open-episode, or missing-evidence policy is outside supported bounds"}),
            ),
        ));
    }
    let request_payload = idempotency_payload(actor, &body);
    if let Some((id, version, stored)) =
        sqlx::query_as::<_, (Uuid, i64, SqlxJson<Value>)>(
            "SELECT id,version,request_payload FROM company_overshoot_detector_policies WHERE company_id=$1 AND idempotency_key=$2",
        )
        .bind(company_id)
        .bind(&key)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|error| db_err("replay overshoot detector policy", error))?
    {
        require_same_request(&stored.0, &request_payload)?;
        if id != body.policy_id || version != body.version {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({"error":"idempotency key belongs to another overshoot detector policy"})),
            ));
        }
        return Ok(json!({
            "policyId":id,"detectorKey":body.detector_key,"version":version,
            "idempotent":true,"boundedAuthority":"evidence_only_observation",
            "canConfirmEpisode":false,"executionAuthorityCreated":false
        }));
    }
    let approval: Option<(
        String,
        String,
        String,
        String,
        String,
        SqlxJson<Value>,
        Option<String>,
        Option<String>,
        Option<DateTime<Utc>>,
        Option<DateTime<Utc>>,
    )> = sqlx::query_as(
        r#"SELECT status,risk_domain,action_type,subject_type,subject_id,request_payload,
                  requested_by,decided_by,decided_at,expires_at
             FROM company_approval_requests
            WHERE company_id=$1 AND id=$2 FOR SHARE"#,
    )
    .bind(company_id)
    .bind(body.approval_request_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| db_err("load overshoot detector policy approval", error))?;
    let Some((
        status,
        risk_domain,
        action_type,
        subject_type,
        subject_id,
        approval_payload,
        requested_by,
        decided_by,
        decided_at,
        approval_expires_at,
    )) = approval
    else {
        return Err((
            StatusCode::PRECONDITION_FAILED,
            Json(json!({"error":"overshoot detector policy approval does not exist"})),
        ));
    };
    let independently_approved = status == "approved"
        && risk_domain == "resilience"
        && action_type == "activate_overshoot_detector_policy"
        && subject_type == "company"
        && subject_id == company_id.to_string()
        && requested_by.is_some()
        && decided_by.is_some()
        && requested_by != decided_by
        && decided_at.is_some()
        && approval_expires_at.is_none_or(|expires_at| expires_at > Utc::now());
    let active_owner_decider = approval_has_authorized_human_decider_tx(
        tx,
        company_id,
        body.approval_request_id,
        decided_by.as_deref(),
        "activate_overshoot_detector_policy",
    )
    .await
    .map_err(|error| db_err("revalidate overshoot detector approval owner", error))?;
    // Semantic comparison, not raw serde_json::Value equality: an approval
    // that writes an equivalent timestamp format (+00:00 vs Z, different
    // precision) or an integer boundary (1 vs 1.0) must still match, the same
    // way register_response_policy's exact_approval check does below.
    let exact_approval = approval_payload.0.get("schema").and_then(Value::as_str)
        == Some("company_overshoot_detector_policy_approval.v1")
        && approval_payload
            .0
            .get("policyId")
            .and_then(Value::as_str)
            .and_then(|id| Uuid::parse_str(id).ok())
            == Some(body.policy_id)
        && approval_payload.0.get("detectorKey").and_then(Value::as_str)
            == Some(body.detector_key.as_str())
        && json_integer_equals(approval_payload.0.get("version"), body.version)
        && approval_payload.0.get("name").and_then(Value::as_str) == Some(body.name.as_str())
        && approval_payload.0.get("affectedCapacityDimensions")
            == Some(&json!(body.affected_capacity_dimensions))
        && approval_payload.0.get("conditions") == Some(&json!(body.conditions))
        && json_integer_equals(
            approval_payload.0.get("persistenceSeconds"),
            body.persistence_seconds,
        )
        && json_integer_equals(
            approval_payload.0.get("sampleIntervalSeconds"),
            body.sample_interval_seconds,
        )
        && json_integer_equals(
            approval_payload.0.get("freshnessSeconds"),
            body.freshness_seconds,
        )
        && json_integer_equals(
            approval_payload.0.get("cooldownSeconds"),
            body.cooldown_seconds,
        )
        && json_integer_equals(
            approval_payload.0.get("maxOpenEpisodes"),
            i64::from(body.max_open_episodes),
        )
        && approval_payload
            .0
            .get("missingEvidenceBehavior")
            .and_then(Value::as_str)
            == Some(body.missing_evidence_behavior.as_str())
        && approval_payload.0.get("resolutionConditions") == Some(&json!(body.resolution_conditions))
        && approval_payload
            .0
            .get("effectiveAt")
            .and_then(Value::as_str)
            .and_then(|time| DateTime::parse_from_rfc3339(time).ok())
            .map(|time| time.with_timezone(&Utc))
            == Some(body.effective_at)
        && approval_payload
            .0
            .get("expiresAt")
            .and_then(Value::as_str)
            .and_then(|time| DateTime::parse_from_rfc3339(time).ok())
            .map(|time| time.with_timezone(&Utc))
            == Some(body.expires_at);
    if !independently_approved || !active_owner_decider || !exact_approval {
        return Err((
            StatusCode::PRECONDITION_FAILED,
            Json(
                json!({"error":"overshoot detector policy requires active independent approval bound to its exact evidence-only definition"}),
            ),
        ));
    }
    let next_version: i64 = sqlx::query_scalar(
        "SELECT COALESCE(max(version),0)+1 FROM company_overshoot_detector_policies WHERE company_id=$1 AND detector_key=$2",
    )
    .bind(company_id)
    .bind(&body.detector_key)
    .fetch_one(&mut **tx)
    .await
    .map_err(|error| db_err("read overshoot detector policy version", error))?;
    if body.version != next_version {
        return Err((
            StatusCode::CONFLICT,
            Json(
                json!({"error":"overshoot detector policy version conflict","expected":next_version,"requested":body.version}),
            ),
        ));
    }
    sqlx::query(
        r#"INSERT INTO company_overshoot_detector_policies(
             id,company_id,detector_key,version,name,approval_request_id,
             affected_capacity_dimensions,conditions,persistence_seconds,
             sample_interval_seconds,freshness_seconds,cooldown_seconds,
             max_open_episodes,missing_evidence_behavior,resolution_conditions,
             effective_at,expires_at,registered_by,idempotency_key,request_payload
           ) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20)"#,
    )
    .bind(body.policy_id)
    .bind(company_id)
    .bind(&body.detector_key)
    .bind(body.version)
    .bind(&body.name)
    .bind(body.approval_request_id)
    .bind(&body.affected_capacity_dimensions)
    .bind(SqlxJson(body.conditions.clone()))
    .bind(body.persistence_seconds)
    .bind(body.sample_interval_seconds)
    .bind(body.freshness_seconds)
    .bind(body.cooldown_seconds)
    .bind(body.max_open_episodes)
    .bind(&body.missing_evidence_behavior)
    .bind(SqlxJson(body.resolution_conditions.clone()))
    .bind(body.effective_at)
    .bind(body.expires_at)
    .bind(actor)
    .bind(key)
    .bind(SqlxJson(request_payload))
    .execute(&mut **tx)
    .await
    .map_err(|error| db_err("register overshoot detector policy", error))?;
    Ok(json!({
        "policyId":body.policy_id,"detectorKey":body.detector_key,"version":body.version,
        "conditions":body.conditions,"persistenceSeconds":body.persistence_seconds,
        "effectiveAt":body.effective_at,"expiresAt":body.expires_at,
        "boundedAuthority":"evidence_only_observation","canConfirmEpisode":false,
        "executionAuthorityCreated":false,"idempotent":false
    }))
}

async fn register_response_policy(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    mut body: ResponsePolicyRegistration,
) -> Result<Value, ApiError> {
    let key = require_text(&body.idempotency_key, "idempotencyKey")?;
    if body.policy_id.is_nil() || body.version <= 0 {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"policyId must be non-nil and version must be positive"})),
        ));
    }
    if !(1..=5).contains(&body.max_alerts_per_proposal)
        || body.allowed_actions.is_empty()
        || body.allowed_actions.len() > 5
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(
                json!({"error":"allowedActions and maxAlertsPerProposal must each be between 1 and 5"}),
            ),
        ));
    }
    let allowed = [
        "notify_operator",
        "request_human_review",
        "recommend_admission_pause",
        "recommend_budget_hold",
        "recommend_provider_failover",
    ];
    for action in &mut body.allowed_actions {
        *action = action.trim().to_string();
        require_enum(action, "allowedActions", &allowed)?;
    }
    body.allowed_actions.sort();
    if body
        .allowed_actions
        .windows(2)
        .any(|pair| pair[0] == pair[1])
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"allowedActions must be unique"})),
        ));
    }
    // maxAlertsPerProposal caps how many of this policy's allowedActions a
    // single proposal activation may use (enforced in activate_bounded_actions
    // below); it must not also cap the size of allowedActions itself, or a
    // policy could never allow more actions than its own per-proposal cap.
    if body.expires_at <= body.effective_at
        || body.expires_at > body.effective_at + chrono::Duration::days(365)
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"policy effective-time bounds are invalid"})),
        ));
    }
    let request_payload = idempotency_payload(actor, &body);
    if let Some((id, version, stored)) =
        sqlx::query_as::<_, (Uuid, i64, SqlxJson<Value>)>(
            "SELECT id,version,request_payload FROM company_resilience_response_policies WHERE company_id=$1 AND idempotency_key=$2",
        )
        .bind(company_id)
        .bind(&key)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|error| db_err("replay resilience response policy", error))?
    {
        require_same_request(&stored.0, &request_payload)?;
        if id != body.policy_id || version != body.version {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({"error":"idempotency key belongs to another response policy"})),
            ));
        }
        return Ok(json!({
            "policyId":id,"version":version,"idempotent":true,
            "boundedAuthority":"operator_alert_only","executionAuthorityCreated":false
        }));
    }
    let approval: Option<(
        String,
        String,
        String,
        String,
        String,
        SqlxJson<Value>,
        Option<String>,
        Option<String>,
        Option<DateTime<Utc>>,
        Option<DateTime<Utc>>,
    )> = sqlx::query_as(
        r#"SELECT status,risk_domain,action_type,subject_type,subject_id,request_payload,
                  requested_by,decided_by,decided_at,expires_at
             FROM company_approval_requests
            WHERE company_id=$1 AND id=$2
            FOR SHARE"#,
    )
    .bind(company_id)
    .bind(body.approval_request_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| db_err("load resilience response policy approval", error))?;
    let Some((
        status,
        risk_domain,
        action_type,
        subject_type,
        subject_id,
        approval_payload,
        requested_by,
        decided_by,
        decided_at,
        approval_expires_at,
    )) = approval
    else {
        return Err((
            StatusCode::PRECONDITION_FAILED,
            Json(json!({"error":"response policy approval does not exist"})),
        ));
    };
    let independently_approved = status == "approved"
        && risk_domain == "resilience"
        && action_type == "activate_resilience_response_policy"
        && subject_type == "company"
        && subject_id == company_id.to_string()
        && requested_by.is_some()
        && decided_by.is_some()
        && requested_by != decided_by
        && decided_at.is_some()
        && approval_expires_at.is_none_or(|expires_at| expires_at > Utc::now());
    let active_owner_decider = approval_has_authorized_human_decider_tx(
        tx,
        company_id,
        body.approval_request_id,
        decided_by.as_deref(),
        "activate_resilience_response_policy",
    )
    .await
    .map_err(|error| db_err("revalidate resilience response approval owner", error))?;
    let exact_approval = approval_payload.0.get("schema").and_then(Value::as_str)
        == Some("company_resilience_response_policy_approval.v1")
        && approval_payload
            .0
            .get("policyId")
            .and_then(Value::as_str)
            .and_then(|id| Uuid::parse_str(id).ok())
            == Some(body.policy_id)
        && approval_payload.0.get("version").and_then(Value::as_i64) == Some(body.version)
        && approval_payload.0.get("allowedActions") == Some(&json!(body.allowed_actions))
        && approval_payload
            .0
            .get("maxAlertsPerProposal")
            .and_then(Value::as_i64)
            == Some(i64::from(body.max_alerts_per_proposal))
        && approval_payload
            .0
            .get("effectiveAt")
            .and_then(Value::as_str)
            .and_then(|time| DateTime::parse_from_rfc3339(time).ok())
            .map(|time| time.with_timezone(&Utc))
            == Some(body.effective_at)
        && approval_payload
            .0
            .get("expiresAt")
            .and_then(Value::as_str)
            .and_then(|time| DateTime::parse_from_rfc3339(time).ok())
            .map(|time| time.with_timezone(&Utc))
            == Some(body.expires_at);
    if !independently_approved || !active_owner_decider || !exact_approval {
        return Err((
            StatusCode::PRECONDITION_FAILED,
            Json(
                json!({"error":"response policy requires an active independent approval bound to its exact version and limits"}),
            ),
        ));
    }
    let next_version: i64 = sqlx::query_scalar(
        "SELECT COALESCE(max(version),0)+1 FROM company_resilience_response_policies WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(|error| db_err("read response policy version", error))?;
    if body.version != next_version {
        return Err((
            StatusCode::CONFLICT,
            Json(
                json!({"error":"response policy version conflict","expected":next_version,"requested":body.version}),
            ),
        ));
    }
    sqlx::query(
        r#"INSERT INTO company_resilience_response_policies(
             id,company_id,version,approval_request_id,allowed_actions,
             max_alerts_per_proposal,effective_at,expires_at,registered_by,
             idempotency_key,request_payload
           ) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)"#,
    )
    .bind(body.policy_id)
    .bind(company_id)
    .bind(body.version)
    .bind(body.approval_request_id)
    .bind(SqlxJson(body.allowed_actions.clone()))
    .bind(body.max_alerts_per_proposal)
    .bind(body.effective_at)
    .bind(body.expires_at)
    .bind(actor)
    .bind(key)
    .bind(SqlxJson(request_payload))
    .execute(&mut **tx)
    .await
    .map_err(|error| db_err("register resilience response policy", error))?;
    Ok(json!({
        "policyId":body.policy_id,"version":body.version,"idempotent":false,
        "allowedActions":body.allowed_actions,"effectiveAt":body.effective_at,
        "expiresAt":body.expires_at,"boundedAuthority":"operator_alert_only",
        "executionAuthorityCreated":false
    }))
}

async fn activate_bounded_actions(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    proposal_id: Uuid,
    actor: &str,
    title: &str,
    rationale: &str,
    actions: &[String],
) -> Result<Value, ApiError> {
    let policy: Option<(Uuid, i64, SqlxJson<Vec<String>>, i32, DateTime<Utc>)> = sqlx::query_as(
        r#"SELECT id,version,allowed_actions,max_alerts_per_proposal,expires_at
                 FROM company_resilience_response_policies
                WHERE company_id=$1
                  AND effective_at<=transaction_timestamp()
                  AND expires_at>transaction_timestamp()
                ORDER BY version DESC,effective_at DESC,id DESC
                LIMIT 1"#,
    )
    .bind(company_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| db_err("load active resilience response policy", error))?;
    let Some((policy_id, policy_version, allowed_actions, max_alerts, policy_expires_at)) = policy
    else {
        return Err((
            StatusCode::PRECONDITION_FAILED,
            Json(
                json!({"error":"activation requires an effective independently approved resilience response policy"}),
            ),
        ));
    };
    let allowed = allowed_actions
        .0
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>();
    if actions.len() > max_alerts as usize || actions.iter().any(|action| !allowed.contains(action))
    {
        return Err((
            StatusCode::PRECONDITION_FAILED,
            Json(json!({
                "error":"proposal actions exceed the active resilience response policy",
                "policyId":policy_id,"policyVersion":policy_version
            })),
        ));
    }
    let mut receipts = Vec::with_capacity(actions.len());
    for action in actions {
        let receipt_id = Uuid::new_v4();
        let severity = match action.as_str() {
            "request_human_review" => "critical",
            "notify_operator" => "info",
            _ => "warning",
        };
        let details = json!({
            "schema":"company_bounded_resilience_response_action.v1",
            "policyId":policy_id,
            "policyVersion":policy_version,
            "proposalId":proposal_id,
            "effect":"operator_alert_only",
            "forbiddenEffects":[
                "task_mutation","run_creation","admission_mutation","runtime_policy_mutation",
                "capability_grant","connector_delivery","recovery_outbox"
            ]
        });
        sqlx::query(
            r#"INSERT INTO company_resilience_response_action_receipts(
                 id,company_id,proposal_id,policy_id,policy_version,action,result,
                 details,actor,idempotency_key
               ) VALUES($1,$2,$3,$4,$5,$6,'operator_alert_created',$7,$8,$9)"#,
        )
        .bind(receipt_id)
        .bind(company_id)
        .bind(proposal_id)
        .bind(policy_id)
        .bind(policy_version)
        .bind(action)
        .bind(SqlxJson(details.clone()))
        .bind(actor)
        .bind(format!("resilience-action:{proposal_id}:{action}"))
        .execute(&mut **tx)
        .await
        .map_err(|error| db_err("record bounded resilience action", error))?;
        let alert_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_resilience_operator_alerts(
                 company_id,proposal_id,action_receipt_id,action,severity,title,body,
                 evidence,visible_until
               ) VALUES($1,$2,$3,$4,$5,$6,left($7,4000),$8,
                        LEAST($9,transaction_timestamp()+interval '90 days'))
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(proposal_id)
        .bind(receipt_id)
        .bind(action)
        .bind(severity)
        .bind(title)
        .bind(rationale)
        .bind(SqlxJson(details))
        .bind(policy_expires_at)
        .fetch_one(&mut **tx)
        .await
        .map_err(|error| db_err("create resilience operator alert", error))?;
        receipts.push(json!({
            "receiptId":receipt_id,"alertId":alert_id,"action":action,
            "result":"operator_alert_created","executionAuthorityCreated":false
        }));
    }
    Ok(json!({
        "policyId":policy_id,"policyVersion":policy_version,
        "boundedAuthority":"operator_alert_only","receipts":receipts,
        "executionAuthorityCreated":false
    }))
}

async fn transition_response(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    body: ResponseTransition,
) -> Result<Value, ApiError> {
    require_object(&body.payload, "payload")?;
    let reason = require_text(&body.reason, "reason")?;
    let key = require_text(&body.idempotency_key, "idempotencyKey")?;
    let request_payload = idempotency_payload(actor, &body);
    let replay: Option<(Uuid, String, SqlxJson<Value>)> = sqlx::query_as(
        "SELECT proposal_id,to_status,request_payload FROM company_resilience_response_events WHERE company_id=$1 AND idempotency_key=$2",
    ).bind(company_id).bind(&key).fetch_optional(&mut **tx).await
      .map_err(|error| db_err("replay resilience response transition", error))?;
    if let Some((proposal_id, status, stored_request)) = replay {
        require_same_request(&stored_request.0, &request_payload)?;
        if proposal_id != body.proposal_id {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({"error":"idempotency key belongs to another response proposal"})),
            ));
        }
        return Ok(
            json!({"proposalId":proposal_id,"status":status,"idempotent":true,"executionAuthorityCreated":false}),
        );
    }
    let current: Option<(String,i64,String,String,String,SqlxJson<Vec<String>>)> = sqlx::query_as(
        "SELECT status,aggregate_version,proposed_by,title,rationale,bounded_actions FROM company_resilience_response_proposals WHERE company_id=$1 AND id=$2 FOR UPDATE",
    ).bind(company_id).bind(body.proposal_id).fetch_optional(&mut **tx).await
      .map_err(|error| db_err("lock resilience response proposal", error))?;
    let Some((from_status, current_version, proposed_by, title, rationale, bounded_actions)) =
        current
    else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"resilience response proposal not found"})),
        ));
    };
    if current_version != body.expected_version {
        return Err((
            StatusCode::CONFLICT,
            Json(
                json!({"error":"resilience response version conflict","expected":body.expected_version,"current":current_version}),
            ),
        ));
    }
    let transition = body.transition.trim();
    let to_status = match (from_status.as_str(), transition) {
        ("proposed", "verify") => "verified",
        ("proposed" | "verified", "reject") => "rejected",
        ("verified", "approve") => "approved",
        ("approved", "activate") => "active",
        ("active", "measure") => "measured",
        ("active" | "measured", "close") => "closed",
        _ => {
            return Err((
                StatusCode::CONFLICT,
                Json(
                    json!({"error":format!("invalid response transition {transition} from {from_status}")}),
                ),
            ));
        }
    };
    if matches!(transition, "verify" | "approve" | "reject") && actor == proposed_by {
        return Err((
            StatusCode::FORBIDDEN,
            Json(
                json!({"error":"response review and decision must be independent from the proposer"}),
            ),
        ));
    }
    if transition == "measure" {
        let measurement = body.measurement.as_ref().ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"measurement is required for measure transition"})),
            )
        })?;
        require_object(&measurement.measures, "measurement.measures")?;
        sqlx::query(
            r#"INSERT INTO company_resilience_control_measurements(
                company_id,proposal_id,snapshot_id,evidence_as_of,measures,
                rollback_criterion_met,conclusion,actor,idempotency_key
            ) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9)"#,
        )
        .bind(company_id)
        .bind(body.proposal_id)
        .bind(measurement.snapshot_id)
        .bind(measurement.evidence_as_of)
        .bind(SqlxJson(measurement.measures.clone()))
        .bind(measurement.rollback_criterion_met)
        .bind(measurement.conclusion.trim())
        .bind(actor)
        .bind(format!(
            "{}:measurement:{current_version}",
            body.proposal_id
        ))
        .execute(&mut **tx)
        .await
        .map_err(|error| db_err("record resilience control measurement", error))?;
    }
    let mut event_payload = body.payload.clone();
    let activation = if transition == "activate" {
        let activation = activate_bounded_actions(
            tx,
            company_id,
            body.proposal_id,
            actor,
            &title,
            &rationale,
            &bounded_actions.0,
        )
        .await?;
        if let Some(payload) = event_payload.as_object_mut() {
            payload.insert("boundedActivation".into(), activation.clone());
        }
        Some(activation)
    } else {
        None
    };
    let next_version = current_version + 1;
    sqlx::query(
        r#"UPDATE company_resilience_response_proposals SET
            status=$3,aggregate_version=$4,
            verified_by=CASE WHEN $5='verify' OR ($5='reject' AND verified_by IS NULL) THEN $6 ELSE verified_by END,
            verified_at=CASE WHEN $5='verify' OR ($5='reject' AND verified_at IS NULL) THEN transaction_timestamp() ELSE verified_at END,
            decided_by=CASE WHEN $5 IN ('approve','reject') THEN $6 ELSE decided_by END,
            decided_at=CASE WHEN $5 IN ('approve','reject') THEN transaction_timestamp() ELSE decided_at END,
            activated_by=CASE WHEN $5='activate' THEN $6 ELSE activated_by END,
            activated_at=CASE WHEN $5='activate' THEN transaction_timestamp() ELSE activated_at END,
            measured_at=CASE WHEN $5='measure' THEN transaction_timestamp() ELSE measured_at END
        WHERE company_id=$1 AND id=$2"#,
    ).bind(company_id).bind(body.proposal_id).bind(to_status).bind(next_version).bind(transition).bind(actor)
      .execute(&mut **tx).await.map_err(|error| db_err("transition resilience response", error))?;
    let event_type = match transition {
        "verify" => "verified",
        "approve" => "approved",
        "reject" => "rejected",
        "activate" => "activated",
        "measure" => "measured",
        "close" => "closed",
        _ => unreachable!("transition was validated above"),
    };
    sqlx::query(
        r#"INSERT INTO company_resilience_response_events(
            company_id,proposal_id,aggregate_version,event_type,from_status,to_status,
            actor,reason,payload,idempotency_key,request_payload
        ) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)"#,
    )
    .bind(company_id)
    .bind(body.proposal_id)
    .bind(next_version)
    .bind(event_type)
    .bind(&from_status)
    .bind(to_status)
    .bind(actor)
    .bind(reason)
    .bind(SqlxJson(event_payload))
    .bind(&key)
    .bind(SqlxJson(request_payload))
    .execute(&mut **tx)
    .await
    .map_err(|error| db_err("record resilience response event", error))?;
    Ok(json!({
        "proposalId":body.proposal_id,"status":to_status,
        "aggregateVersion":next_version,
        "activationMode":if transition=="activate" {"policy_bounded_operator_alert"} else {"record_only"},
        "boundedActivation":activation,
        "executionAuthorityCreated":false,"idempotent":false
    }))
}

async fn post_command(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<crate::company_os::http_api::VerifiedMutationAdmission>,
    Json(command): Json<ResilienceCommand>,
) -> Result<Json<Value>, ApiError> {
    let Some(pool) = state.company_db.as_ref() else {
        return Err(no_db());
    };
    admission.require_company(company_id)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_err("begin resilience command", error))?;
    crate::company_os::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE).await?;
    let (actor, governance) = crate::company_os::http_api::revalidate_mutation_admission_tx(
        &mut tx, &headers, &admission, SCOPE,
    )
    .await?;
    let (action, subject_type, result) = match command {
        ResilienceCommand::RecordEpisodeTransition(body) => (
            "resilience_episode_transition_recorded",
            "company_resilience_episode",
            record_episode(&mut tx, company_id, &actor, body).await?,
        ),
        ResilienceCommand::RecordProviderSnapshot(body) => (
            "provider_observation_snapshot_recorded",
            "company_provider_observation_snapshot",
            record_provider_snapshot(&mut tx, company_id, &actor, body).await?,
        ),
        ResilienceCommand::RecordThresholdCrossing(body) => (
            "threshold_crossing_recorded",
            "company_threshold_crossing",
            record_threshold_crossing(&mut tx, company_id, &actor, body).await?,
        ),
        ResilienceCommand::RecordOutputAttribution(body) => (
            "output_attribution_recorded",
            "company_output_attribution",
            record_output_attribution(&mut tx, company_id, &actor, body).await?,
        ),
        ResilienceCommand::RegisterOvershootDetectorPolicy(body) => (
            "overshoot_detector_policy_registered",
            "company_overshoot_detector_policy",
            register_overshoot_detector_policy(&mut tx, company_id, &actor, body).await?,
        ),
        ResilienceCommand::RegisterResponsePolicy(body) => (
            "resilience_response_policy_registered",
            "company_resilience_response_policy",
            register_response_policy(&mut tx, company_id, &actor, body).await?,
        ),
        ResilienceCommand::ProposeResponse(body) => (
            "resilience_response_proposed",
            "company_resilience_response",
            propose_response(&mut tx, company_id, &actor, body).await?,
        ),
        ResilienceCommand::TransitionResponse(body) => (
            "resilience_response_transition_recorded",
            "company_resilience_response",
            transition_response(&mut tx, company_id, &actor, body).await?,
        ),
    };
    let subject_id = result
        .get("proposalId")
        .or_else(|| result.get("id"))
        .or_else(|| result.get("snapshotId"))
        .or_else(|| result.get("thresholdCrossingId"))
        .or_else(|| result.get("outputAttributionId"))
        .or_else(|| result.get("policyId"))
        .map(Value::to_string)
        .unwrap_or_else(|| company_id.to_string());
    crate::company_os::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        action,
        subject_type,
        subject_id.trim_matches('"'),
        result.clone(),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| db_err("commit resilience command", error))?;
    Ok(Json(
        json!({"ok":true,"record":result,"executionAuthorityCreated":false}),
    ))
}

pub(super) fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/intelligence/resilience/records",
        post(post_command),
    )
}

#[cfg(test)]
#[path = "commands/tests.rs"]
mod tests;
