//! Projection and crossing history for thresholds owned elsewhere in Company OS.
//!
//! This module deliberately owns neither threshold values nor their effects. It
//! reads canonical owner ledgers, exposes one registry shape, and appends only
//! analytical side-change evidence.

use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, FromRow, Postgres, Transaction};
use std::collections::BTreeSet;
use uuid::Uuid;

use super::threshold_semantics::ComparisonOperator;

const RECONCILER: &str = "company_resilience_threshold_reconciler";

#[derive(Clone, Debug)]
pub(crate) struct ActiveThreshold {
    pub family: String,
    pub owner: String,
    pub key: String,
    pub version: String,
    pub metric: String,
    pub observed_value: Option<f64>,
    pub boundary_value: f64,
    pub boundary_semantics: Value,
    pub affected_transition: String,
    pub failure_behavior: String,
    pub source: String,
    pub evidence_as_of: DateTime<Utc>,
    pub scope: Value,
    pub producer: &'static str,
}

impl ActiveThreshold {
    pub(crate) fn current_distance(&self) -> Option<f64> {
        self.observed_value.and_then(|observed| {
            signed_distance(observed, self.boundary_value, &self.boundary_semantics)
        })
    }
}

#[derive(Debug, FromRow)]
struct AutonomyRow {
    updated_at: DateTime<Utc>,
    max_concurrent_runs: i32,
    daily_budget_usd: Option<f64>,
    occupied_task_slots: i64,
    spend_today_usd: f64,
    evidence_as_of: DateTime<Utc>,
}

#[derive(Debug, FromRow)]
struct EvalPromotionRow {
    id: Uuid,
    version: String,
    mean_score: f64,
    pass_threshold: f64,
    evidence_as_of: DateTime<Utc>,
}

#[derive(Debug, FromRow)]
struct ConfidenceRow {
    id: Uuid,
    head: String,
    version: String,
    confidence: f64,
    confidence_threshold: f64,
    evidence_as_of: DateTime<Utc>,
}

#[derive(Debug, FromRow)]
struct RiskRow {
    id: Uuid,
    user_ref: String,
    action_kind: String,
    decision_shape_hash: String,
    version: String,
    risk_threshold: f64,
    risk_score: Option<f64>,
    evidence_as_of: DateTime<Utc>,
}

#[derive(Debug, FromRow)]
struct TaskBoundaryRow {
    id: Uuid,
    title: String,
    boundary_at: DateTime<Utc>,
    sla_policy: Option<String>,
    evidence_as_of: DateTime<Utc>,
}

#[derive(Debug, FromRow)]
struct ProviderQuotaRow {
    id: Uuid,
    provider_key: String,
    model: String,
    quota_status: String,
    evidence_as_of: DateTime<Utc>,
}

#[derive(Debug, FromRow)]
struct QualityRow {
    metric: String,
    metric_key: String,
    higher_is_better: bool,
    bound_value: f64,
    dataset_content_hash: String,
    created_at: DateTime<Utc>,
    observed_value: Option<f64>,
    observed_at: Option<DateTime<Utc>>,
}

fn safe_key(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_') {
                character
            } else {
                '_'
            }
        })
        .collect()
}

pub(crate) async fn load(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<Vec<ActiveThreshold>, sqlx::Error> {
    let mut thresholds = Vec::new();
    let autonomy = sqlx::query_as::<_, AutonomyRow>(
        r#"SELECT policy.updated_at,policy.max_concurrent_runs,
                  policy.daily_budget_usd::float8 AS daily_budget_usd,
                  (SELECT count(DISTINCT run.task_id)::bigint
                     FROM agent_runs run
                    WHERE run.company_id=policy.company_id
                      AND run.status='running' AND run.task_id IS NOT NULL
                      AND run.external_system IN ('hsm','hsm_auto','external_adapter')
                      AND COALESCE(run.meta->>'task_lifecycle_authority','canonical')<>'none')
                    AS occupied_task_slots,
                  (SELECT COALESCE(sum(event.amount),0)::float8
                     FROM spend_events event
                    WHERE event.company_id=policy.company_id AND event.unit='usd'
                      AND event.created_at>=date_trunc('day',transaction_timestamp()))
                    AS spend_today_usd,
                  transaction_timestamp() AS evidence_as_of
             FROM company_autonomy_policies policy WHERE policy.company_id=$1"#,
    )
    .bind(company_id)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some(row) = autonomy {
        let version = row.updated_at.to_rfc3339();
        thresholds.push(ActiveThreshold {
            family: "capacity".into(),
            owner: "company_autonomy_policy".into(),
            key: "company.concurrent_runs".into(),
            version: version.clone(),
            metric: "occupied_canonical_task_slots".into(),
            observed_value: Some(row.occupied_task_slots as f64),
            boundary_value: f64::from(row.max_concurrent_runs),
            boundary_semantics: json!({"operator":">=","inclusive":true}),
            affected_transition: "canonical_run_admission_refused".into(),
            failure_behavior: "fail_closed".into(),
            source: "company_autonomy_policies.max_concurrent_runs".into(),
            evidence_as_of: row.evidence_as_of,
            scope: json!({"unit":"canonical_task_slots"}),
            producer: RECONCILER,
        });
        if let Some(limit) = row.daily_budget_usd {
            thresholds.push(ActiveThreshold {
                family: "budget".into(),
                owner: "company_autonomy_policy".into(),
                key: "company.daily_budget_usd".into(),
                version,
                metric: "daily_spend_usd".into(),
                observed_value: Some(row.spend_today_usd),
                boundary_value: limit,
                boundary_semantics: json!({"operator":">=","inclusive":true,"window":"database_day"}),
                affected_transition: "autonomous_admission_refused".into(),
                failure_behavior: "fail_closed".into(),
                source: "company_autonomy_policies.daily_budget_usd".into(),
                evidence_as_of: row.evidence_as_of,
                scope: json!({"unit":"usd_per_database_day"}),
                producer: RECONCILER,
            });
        }
    }

    if let Some(row) = sqlx::query_as::<_, EvalPromotionRow>(
        r#"SELECT run.id,
                  COALESCE(run.dataset_content_hash,run.scorer_version,'unversioned') AS version,
                  run.mean_score::float8 AS mean_score,
                  run.pass_threshold::float8 AS pass_threshold,
                  run.finished_at AS evidence_as_of
             FROM company_eval_runs run
            WHERE run.company_id=$1 AND run.mean_score IS NOT NULL
            ORDER BY run.finished_at DESC,run.id DESC LIMIT 1"#,
    )
    .bind(company_id)
    .fetch_optional(&mut **tx)
    .await?
    {
        thresholds.push(ActiveThreshold {
            family: "promotion".into(),
            owner: "company_eval_run".into(),
            key: "promotion.eval.mean_score".into(),
            version: row.version,
            metric: "mean_score".into(),
            observed_value: Some(row.mean_score),
            boundary_value: row.pass_threshold,
            boundary_semantics: json!({"operator":">=","inclusive":true}),
            affected_transition: "eval_candidate_passed".into(),
            failure_behavior: "fail_closed".into(),
            source: "company_eval_runs.pass_threshold".into(),
            evidence_as_of: row.evidence_as_of,
            scope: json!({"evalRunId":row.id}),
            producer: RECONCILER,
        });
    }

    let confidence = sqlx::query_as::<_, ConfidenceRow>(
        r#"SELECT DISTINCT ON (decision.head)
                  decision.id,decision.head,version.version,
                  decision.confidence::float8 AS confidence,
                  (version.policy->>'confidence_threshold')::float8 AS confidence_threshold,
                  decision.created_at AS evidence_as_of
             FROM trace_router_decisions decision
             JOIN trace_router_versions version
               ON version.company_id=decision.company_id
              AND version.id=decision.router_version_id
            WHERE decision.company_id=$1
              AND jsonb_typeof(version.policy->'confidence_threshold')='number'
            ORDER BY decision.head,decision.created_at DESC,decision.id DESC"#,
    )
    .bind(company_id)
    .fetch_all(&mut **tx)
    .await?;
    for row in confidence {
        thresholds.push(ActiveThreshold {
            family: "confidence".into(),
            owner: "trace_router_policy".into(),
            key: format!("trace_router.confidence.{}", safe_key(&row.head)),
            version: row.version,
            metric: "routing_confidence".into(),
            observed_value: Some(row.confidence),
            boundary_value: row.confidence_threshold,
            boundary_semantics: json!({"operator":">=","inclusive":true}),
            affected_transition: "trace_router_frontier_escalation".into(),
            failure_behavior: "fail_closed".into(),
            source: "trace_router_versions.policy.confidence_threshold".into(),
            evidence_as_of: row.evidence_as_of,
            scope: json!({"decisionId":row.id,"head":row.head}),
            producer: RECONCILER,
        });
    }

    let risks = sqlx::query_as::<_, RiskRow>(
        r#"SELECT preference.id,preference.user_ref,preference.action_kind,
                  preference.decision_shape_hash,
                  preference.updated_at::text AS version,
                  preference.risk_threshold::float8 AS risk_threshold,
                  observed.risk_score::float8 AS risk_score,
                  COALESCE(observed.created_at,preference.updated_at) AS evidence_as_of
             FROM hitl_preferences preference
             LEFT JOIN LATERAL (
                 SELECT event.risk_score,event.created_at
                   FROM hitl_override_events event
                  WHERE event.company_id=preference.company_id
                    AND event.user_ref=preference.user_ref
                    AND event.action_kind=preference.action_kind
                    AND event.decision_shape_hash=preference.decision_shape_hash
                  ORDER BY event.created_at DESC,event.id DESC LIMIT 1
             ) observed ON true
            WHERE preference.company_id=$1 AND preference.mode='ask'
            ORDER BY preference.updated_at DESC,preference.id LIMIT 100"#,
    )
    .bind(company_id)
    .fetch_all(&mut **tx)
    .await?;
    for row in risks {
        thresholds.push(ActiveThreshold {
            family: "risk".into(),
            owner: "hitl_preference".into(),
            key: format!(
                "hitl.risk.{}.{}.{}",
                safe_key(&row.user_ref),
                safe_key(&row.action_kind),
                safe_key(&row.decision_shape_hash)
            ),
            version: row.version,
            metric: "action_risk_score".into(),
            observed_value: row.risk_score,
            boundary_value: row.risk_threshold,
            boundary_semantics: json!({"operator":">=","inclusive":true}),
            affected_transition: "human_interruption_required".into(),
            failure_behavior: "fail_closed".into(),
            source: "hitl_preferences.risk_threshold".into(),
            evidence_as_of: row.evidence_as_of,
            scope: json!({"preferenceId":row.id,"actionKind":row.action_kind,"decisionShapeHash":row.decision_shape_hash}),
            producer: RECONCILER,
        });
    }

    let deadlines = sqlx::query_as::<_, TaskBoundaryRow>(
        r#"SELECT task.id,task.title,task.due_at AS boundary_at,task.sla_policy,
                  transaction_timestamp() AS evidence_as_of
             FROM tasks task
            WHERE task.company_id=$1 AND task.due_at IS NOT NULL
              AND task.state NOT IN ('done','closed','cancelled')
            ORDER BY task.due_at,task.id LIMIT 200"#,
    )
    .bind(company_id)
    .fetch_all(&mut **tx)
    .await?;
    for row in deadlines {
        thresholds.push(ActiveThreshold {
            family: "deadline".into(),
            owner: "task_operational_state".into(),
            key: format!("task.deadline.{}", row.id),
            version: row.boundary_at.to_rfc3339(),
            metric: "database_time_epoch_seconds".into(),
            observed_value: Some(row.evidence_as_of.timestamp_millis() as f64 / 1_000.0),
            boundary_value: row.boundary_at.timestamp_millis() as f64 / 1_000.0,
            boundary_semantics: json!({"operator":">=","inclusive":true,"timeBasis":"database_time"}),
            affected_transition: "task_overdue".into(),
            failure_behavior: "advisory".into(),
            source: "tasks.due_at".into(),
            evidence_as_of: row.evidence_as_of,
            scope: json!({"taskId":row.id,"title":row.title,"slaPolicy":row.sla_policy}),
            producer: RECONCILER,
        });
    }

    let review_slas = sqlx::query_as::<_, TaskBoundaryRow>(
        r#"SELECT task.id,task.title,task.escalate_after AS boundary_at,task.sla_policy,
                  transaction_timestamp() AS evidence_as_of
             FROM tasks task
            WHERE task.company_id=$1 AND task.escalate_after IS NOT NULL
              AND COALESCE(task.requires_human,false)
              AND task.state NOT IN ('done','closed','cancelled')
            ORDER BY task.escalate_after,task.id LIMIT 200"#,
    )
    .bind(company_id)
    .fetch_all(&mut **tx)
    .await?;
    for row in review_slas {
        thresholds.push(ActiveThreshold {
            family: "review_sla".into(),
            owner: "task_operational_state".into(),
            key: format!("human_review.sla.{}", row.id),
            version: row.boundary_at.to_rfc3339(),
            metric: "database_time_epoch_seconds".into(),
            observed_value: Some(row.evidence_as_of.timestamp_millis() as f64 / 1_000.0),
            boundary_value: row.boundary_at.timestamp_millis() as f64 / 1_000.0,
            boundary_semantics: json!({"operator":">=","inclusive":true,"timeBasis":"database_time"}),
            affected_transition: "sla_escalation_job_eligible".into(),
            failure_behavior: "fail_closed".into(),
            source: "tasks.escalate_after".into(),
            evidence_as_of: row.evidence_as_of,
            scope: json!({"taskId":row.id,"title":row.title,"slaPolicy":row.sla_policy}),
            producer: RECONCILER,
        });
    }

    let provider_quota = sqlx::query_as::<_, ProviderQuotaRow>(
        r#"SELECT DISTINCT ON (observation.provider_key,observation.details->>'model')
                  observation.id,observation.provider_key,
                  COALESCE(observation.details->>'model','unknown') AS model,
                  observation.quota->>'status' AS quota_status,
                  observation.evidence_as_of
             FROM company_provider_observations observation
            WHERE observation.company_id=$1
              AND observation.quota->>'status' IN ('ready','quota_exhausted')
            ORDER BY observation.provider_key,observation.details->>'model',
                     observation.evidence_as_of DESC,observation.id DESC"#,
    )
    .bind(company_id)
    .fetch_all(&mut **tx)
    .await?;
    for row in provider_quota {
        thresholds.push(ActiveThreshold {
            family: "provider_quota".into(),
            owner: "upstream_provider_quota".into(),
            key: format!(
                "provider.quota_exhausted.{}.{}",
                safe_key(&row.provider_key),
                safe_key(&row.model)
            ),
            version: "hsm.company_os.provider_readiness.v1".into(),
            metric: "quota_exhausted_flag".into(),
            observed_value: Some(f64::from(row.quota_status == "quota_exhausted")),
            boundary_value: 1.0,
            boundary_semantics: json!({"operator":">=","inclusive":true,"encoding":{"ready":0,"quota_exhausted":1}}),
            affected_transition: "provider_admission_unavailable".into(),
            failure_behavior: "fail_closed".into(),
            source: "company_provider_observations.quota.status".into(),
            evidence_as_of: row.evidence_as_of,
            scope: json!({"observationId":row.id,"provider":row.provider_key,"model":row.model}),
            producer: RECONCILER,
        });
    }

    let quality = sqlx::query_as::<_, QualityRow>(
        r#"SELECT DISTINCT ON (bound.metric,bound.metric_key,bound.dataset_content_hash)
                  bound.metric,bound.metric_key,bound.higher_is_better,
                  bound.bound_value::float8 AS bound_value,bound.dataset_content_hash,
                  bound.created_at,
                  measurement.observed_value,measurement.evidence_as_of AS observed_at
             FROM company_quality_ratchet bound
             LEFT JOIN LATERAL (
                 SELECT CASE bound.metric
                          WHEN 'mean_score' THEN run.mean_score
                          WHEN 'finalize_rate' THEN run.finalize_rate
                          WHEN 'error_rate' THEN run.error_rate
                        END::float8 AS observed_value,
                        run.finished_at AS evidence_as_of
                   FROM company_eval_runs run
                  WHERE run.company_id=bound.company_id
                    AND run.dataset_content_hash=bound.dataset_content_hash
                    AND ((bound.metric='mean_score' AND run.mean_score IS NOT NULL)
                      OR (bound.metric='finalize_rate' AND run.finalize_rate IS NOT NULL)
                      OR (bound.metric='error_rate' AND run.error_rate IS NOT NULL))
                  ORDER BY run.finished_at DESC,run.id DESC LIMIT 1
             ) measurement ON true
            WHERE bound.company_id=$1
            ORDER BY bound.metric,bound.metric_key,bound.dataset_content_hash,
                     bound.created_at DESC,bound.id DESC LIMIT 100"#,
    )
    .bind(company_id)
    .fetch_all(&mut **tx)
    .await?;
    for row in quality {
        thresholds.push(ActiveThreshold {
            family: "quality".into(),
            owner: "company_quality_ratchet".into(),
            key: format!("quality.{}.{}", row.metric, row.metric_key),
            version: row.dataset_content_hash.clone(),
            metric: row.metric,
            observed_value: row.observed_value,
            boundary_value: row.bound_value,
            boundary_semantics: json!({
                "operator":if row.higher_is_better {">="} else {"<="},
                "inclusive":true,
                "standingBound":row.bound_value
            }),
            affected_transition: "quality_ratchet_boundary_side_changed".into(),
            failure_behavior: "advisory".into(),
            source: "company_quality_ratchet".into(),
            evidence_as_of: row.observed_at.unwrap_or(row.created_at),
            scope: json!({"metricKey":row.metric_key,"instrument":row.dataset_content_hash}),
            producer: RECONCILER,
        });
    }
    Ok(thresholds)
}

fn comparison_operator(boundary_semantics: &Value) -> Result<ComparisonOperator, sqlx::Error> {
    let operator = boundary_semantics
        .get("operator")
        .and_then(Value::as_str)
        .ok_or_else(|| sqlx::Error::Protocol("projected threshold operator is missing".into()))?;
    ComparisonOperator::parse(operator).map_err(sqlx::Error::Protocol)
}

fn threshold_side(
    observed_value: f64,
    boundary_value: f64,
    boundary_semantics: &Value,
) -> Result<bool, sqlx::Error> {
    Ok(comparison_operator(boundary_semantics)?
        .is_on_condition_side(observed_value, boundary_value))
}

fn signed_distance(
    observed_value: f64,
    boundary_value: f64,
    boundary_semantics: &Value,
) -> Option<f64> {
    comparison_operator(boundary_semantics)
        .ok()
        .map(|operator| operator.signed_distance(observed_value, boundary_value))
}

pub(crate) async fn append_observation(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    snapshot_id: Uuid,
    threshold: &ActiveThreshold,
) -> Result<bool, sqlx::Error> {
    let Some(observed_value) = threshold.observed_value else {
        return Ok(false);
    };
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtext('hsm.company-threshold-crossing.v1'),hashtext($1))",
    )
    .bind(format!(
        "{company_id}:{}:{}:{}",
        threshold.owner, threshold.key, threshold.version
    ))
    .execute(&mut **tx)
    .await?;
    let prior: Option<(f64, f64, SqlxJson<Value>)> = sqlx::query_as(
        r#"SELECT event.observed_value,event.boundary_value,event.boundary_semantics
             FROM company_threshold_crossing_events event
            WHERE event.company_id=$1 AND event.threshold_owner=$2
              AND event.threshold_key=$3 AND event.threshold_version=$4
            ORDER BY event.evidence_as_of DESC,event.recorded_at DESC,event.id DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(&threshold.owner)
    .bind(&threshold.key)
    .bind(&threshold.version)
    .fetch_optional(&mut **tx)
    .await?;
    let prior_side = prior
        .as_ref()
        .map(|(observed, boundary, semantics)| threshold_side(*observed, *boundary, &semantics.0))
        .transpose()?;
    let operator = comparison_operator(&threshold.boundary_semantics)?;
    let current_side = threshold_side(
        observed_value,
        threshold.boundary_value,
        &threshold.boundary_semantics,
    )?;
    if prior_side == Some(current_side) {
        return Ok(false);
    }
    let crossing = operator.crossing_label(prior_side, current_side);
    let idempotency_key = format!("{}:{}", threshold.producer, Uuid::new_v4());
    let request_payload = json!({
        "schema":"company_threshold_owner_observation.v1",
        "family":threshold.family,
        "owner":threshold.owner,
        "key":threshold.key,
        "version":threshold.version,
        "metric":threshold.metric,
        "observedValue":observed_value,
        "boundaryValue":threshold.boundary_value,
        "crossing":crossing,
        "scope":threshold.scope,
        "evidenceAsOf":threshold.evidence_as_of
    });
    sqlx::query(
        r#"INSERT INTO company_threshold_crossing_events(
              company_id,snapshot_id,threshold_owner,threshold_key,threshold_version,
              metric,boundary_semantics,observed_value,boundary_value,crossing,
              affected_transition,failure_behavior,source,evidence_as_of,actor,
              idempotency_key,request_payload
           ) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17)"#,
    )
    .bind(company_id)
    .bind(snapshot_id)
    .bind(&threshold.owner)
    .bind(&threshold.key)
    .bind(&threshold.version)
    .bind(&threshold.metric)
    .bind(SqlxJson(&threshold.boundary_semantics))
    .bind(observed_value)
    .bind(threshold.boundary_value)
    .bind(crossing)
    .bind(&threshold.affected_transition)
    .bind(&threshold.failure_behavior)
    .bind(&threshold.source)
    .bind(threshold.evidence_as_of)
    .bind(threshold.producer)
    .bind(idempotency_key)
    .bind(SqlxJson(request_payload))
    .execute(&mut **tx)
    .await?;
    Ok(true)
}

pub(crate) fn registry(
    thresholds: &[ActiveThreshold],
    latest_crossing: impl Fn(&str, &str, &str) -> Option<Value>,
) -> Value {
    let entries: Vec<Value> = thresholds
        .iter()
        .map(|threshold| {
            json!({
                "id":threshold.key,
                "family":threshold.family,
                "owner":threshold.owner,
                "version":threshold.version,
                "metric":threshold.metric,
                "boundary":threshold.boundary_semantics.clone().as_object().map(|semantics| {
                    let mut boundary=semantics.clone();
                    boundary.insert("value".into(),json!(threshold.boundary_value));
                    Value::Object(boundary)
                }),
                "source":threshold.source,
                "affectedTransition":threshold.affected_transition,
                "failureMode":threshold.failure_behavior,
                "currentValue":threshold.observed_value,
                "currentDistance":threshold.current_distance(),
                "evidenceAsOf":threshold.evidence_as_of,
                "scope":threshold.scope,
                "crossingProducer":threshold.producer,
                "lastCrossing":latest_crossing(&threshold.owner,&threshold.key,&threshold.version)
            })
        })
        .collect();
    let configured_families: BTreeSet<&str> = thresholds
        .iter()
        .map(|threshold| threshold.family.as_str())
        .collect();
    let observed_families: BTreeSet<&str> = thresholds
        .iter()
        .filter(|threshold| threshold.observed_value.is_some())
        .map(|threshold| threshold.family.as_str())
        .collect();
    let expected = [
        "capacity",
        "budget",
        "promotion",
        "confidence",
        "risk",
        "deadline",
        "quality",
        "provider_quota",
        "review_sla",
    ];
    let unconfigured: Vec<&str> = expected
        .into_iter()
        .filter(|family| !configured_families.contains(family))
        .collect();
    let configured_without_measurement: Vec<&str> = configured_families
        .iter()
        .copied()
        .filter(|family| !observed_families.contains(family))
        .collect();
    json!({
        "schema":"company_threshold_registry.v1",
        "authority":"projection_only",
        "ownsThresholds":false,
        "entries":entries,
        "coverage":{
            "expectedFamilies":expected,
            "configuredFamilies":configured_families,
            "observedFamilies":observed_families,
            "unconfiguredFamilies":unconfigured,
            "configuredWithoutCurrentMeasurement":configured_without_measurement,
            "crossingHistory":{
                "storage":"append_only_side_changes",
                "retrieval":"complete_keyset_pagination",
                "capture":"supervised_reconciliation",
                "guarantee":"observed_side_changes_only",
                "mayMissBetweenSamples":true
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use sqlx::PgPool;
    use std::collections::HashSet;

    fn threshold(family: &str, key: &str, observed_value: Option<f64>) -> ActiveThreshold {
        ActiveThreshold {
            family: family.into(),
            owner: "owner-ledger".into(),
            key: key.into(),
            version: "v1".into(),
            metric: "metric".into(),
            observed_value,
            boundary_value: 1.0,
            boundary_semantics: json!({"operator":">=","inclusive":true}),
            affected_transition: "transition".into(),
            failure_behavior: "advisory".into(),
            source: "owner.threshold".into(),
            evidence_as_of: Utc.timestamp_opt(1_800_000_000, 0).unwrap(),
            scope: json!({}),
            producer: RECONCILER,
        }
    }

    #[test]
    fn registry_distinguishes_unconfigured_from_configured_without_measurement() {
        let registry = registry(
            &[
                threshold("capacity", "company.concurrent_runs", Some(0.0)),
                threshold("quality", "quality.mean_score.", None),
            ],
            |_owner, key, _version| {
                (key == "company.concurrent_runs").then(|| json!({"crossing":"exited","key":key}))
            },
        );
        assert_eq!(registry["authority"], "projection_only");
        assert_eq!(registry["ownsThresholds"], false);
        assert_eq!(registry["entries"][0]["boundary"]["value"], 1.0);
        assert_eq!(registry["entries"][0]["lastCrossing"]["crossing"], "exited");
        assert!(registry["coverage"]["configuredWithoutCurrentMeasurement"]
            .as_array()
            .unwrap()
            .iter()
            .any(|family| family == "quality"));
        assert!(registry["coverage"]["unconfiguredFamilies"]
            .as_array()
            .unwrap()
            .iter()
            .any(|family| family == "risk"));
    }

    #[test]
    fn lower_is_better_thresholds_use_their_declared_comparator() {
        let mut lower_is_better = threshold("quality", "quality.error_rate", Some(0.1));
        lower_is_better.boundary_value = 0.2;
        lower_is_better.boundary_semantics = json!({"operator":"<=","inclusive":true});

        assert!(threshold_side(0.1, 0.2, &lower_is_better.boundary_semantics).unwrap());
        assert!(!threshold_side(0.3, 0.2, &lower_is_better.boundary_semantics).unwrap());
        assert_eq!(
            signed_distance(0.1, 0.2, &lower_is_better.boundary_semantics),
            Some(0.1)
        );
        let operator = comparison_operator(&lower_is_better.boundary_semantics).unwrap();
        assert_eq!(operator.crossing_label(Some(false), true), "crossed_down");
        assert_eq!(operator.crossing_label(Some(true), false), "crossed_up");
        let registry = registry(&[lower_is_better], |_owner, _key, _version| None);
        let distance = registry["entries"][0]["currentDistance"]
            .as_f64()
            .expect("lower-is-better registry distance");
        assert!((distance - 0.1).abs() < f64::EPSILON);
        assert!(comparison_operator(&json!({"operator":"<"})).is_err());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn all_configured_owner_families_project_and_record_idempotently(pool: PgPool) {
        let company_id = Uuid::new_v4();
        let task_id = Uuid::new_v4();
        let router_version_id = Uuid::new_v4();
        sqlx::query("SELECT set_config('hsm.event_actor','threshold-test',false),set_config('hsm.event_reason','threshold owner fixture',false),set_config('hsm.task_state_event_actor','threshold-test',false),set_config('hsm.task_state_event_reason','threshold owner fixture',false),set_config('hsm.task_operational_event_actor','threshold-test',false),set_config('hsm.task_operational_event_reason','threshold owner fixture',false),set_config('hsm.hitl_preference_event_actor','threshold-test',false),set_config('hsm.hitl_preference_event_reason','threshold owner fixture',false)")
            .execute(&pool)
            .await
            .expect("configure fixture event provenance");
        sqlx::query(
            "INSERT INTO companies(id,slug,display_name) VALUES($1,$2,'Threshold families')",
        )
        .bind(company_id)
        .bind(format!("threshold-families-{company_id}"))
        .execute(&pool)
        .await
        .expect("insert company");
        sqlx::query("INSERT INTO company_autonomy_policies(company_id,max_concurrent_runs,daily_budget_usd) VALUES($1,3,100)")
            .bind(company_id)
            .execute(&pool)
            .await
            .expect("insert autonomy thresholds");
        sqlx::query(
            r#"INSERT INTO company_eval_runs(
                 company_id,candidate,n_tasks,mean_score,pass_threshold,passed,summary,
                 dataset_content_hash
               ) VALUES($1,'candidate',10,0.82,0.75,true,'{}',repeat('a',64))"#,
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("insert promotion threshold evidence");
        sqlx::query(
            r#"INSERT INTO trace_router_versions(id,company_id,version,title,policy)
               VALUES($1,$2,'router-v1','fixture','{"confidence_threshold":0.72}')"#,
        )
        .bind(router_version_id)
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("insert confidence owner");
        sqlx::query(
            r#"INSERT INTO trace_router_decisions(
                 company_id,router_version_id,head,decision,confidence,escalate,features
               ) VALUES($1,$2,'worker_path','thin_local',0.81,false,'{}')"#,
        )
        .bind(company_id)
        .bind(router_version_id)
        .execute(&pool)
        .await
        .expect("insert confidence observation");
        sqlx::query(
            r#"INSERT INTO hitl_preferences(
                 company_id,user_ref,action_kind,mode,risk_threshold
               ) VALUES($1,'reviewer-a','tool_execution','ask',0.5)"#,
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("insert risk owner");
        sqlx::query(
            r#"INSERT INTO hitl_override_events(
                 company_id,user_ref,action_kind,risk_score,os_decision,human_override,
                 direction,context
               ) VALUES($1,'reviewer-a','tool_execution',0.7,'proceed','blocked',
                        'toward_ask','{}')"#,
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("insert risk observation");
        sqlx::query(
            r#"INSERT INTO tasks(
                 id,company_id,title,display_number,state,requires_human,due_at,
                 escalate_after,sla_policy
               ) VALUES($1,$2,'Human review',1,'open',true,
                        transaction_timestamp()+interval '24 hours',
                        transaction_timestamp()+interval '4 hours','human-review-4h')"#,
        )
        .bind(task_id)
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("insert deadline and review SLA owners");
        let provider_snapshot_id = Uuid::new_v4();
        let evidence_as_of = Utc::now() - chrono::Duration::seconds(1);
        sqlx::query(
            r#"INSERT INTO company_provider_observation_snapshots(
                 snapshot_id,company_id,evidence_as_of,expected_provider_count,source,actor,
                 idempotency_key,request_payload
               ) VALUES($1,$2,$3,1,'fixture','threshold-test','provider-snapshot','{}')"#,
        )
        .bind(provider_snapshot_id)
        .bind(company_id)
        .bind(evidence_as_of)
        .execute(&pool)
        .await
        .expect("insert provider snapshot");
        sqlx::query(
            r#"INSERT INTO company_provider_observations(
                 company_id,snapshot_id,provider_key,health,quota,source,details,
                 evidence_as_of,actor,idempotency_key
               ) VALUES($1,$2,'omp','healthy','{"status":"ready"}','fixture',
                        '{"model":"anthropic/claude-opus-5"}',$3,'threshold-test',
                        'provider-observation')"#,
        )
        .bind(company_id)
        .bind(provider_snapshot_id)
        .bind(evidence_as_of)
        .execute(&pool)
        .await
        .expect("insert provider quota observation");
        sqlx::query(
            r#"INSERT INTO company_quality_ratchet(
                 company_id,metric,metric_key,higher_is_better,bound_value,direction,
                 established_by,dataset_content_hash,evidence
               ) VALUES($1,'mean_score','',true,0.8,'establish','quality_ratchet',
                        repeat('a',64),'{}')"#,
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("insert quality owner");

        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, company_id)
            .await
            .expect("begin catalog projection");
        let active = load(&mut tx, company_id).await.expect("load owner catalog");
        let families: HashSet<&str> = active
            .iter()
            .map(|threshold| threshold.family.as_str())
            .collect();
        assert_eq!(
            families,
            HashSet::from([
                "capacity",
                "budget",
                "promotion",
                "confidence",
                "risk",
                "deadline",
                "review_sla",
                "provider_quota",
                "quality",
            ])
        );
        let snapshot_id = Uuid::new_v4();
        let mut appended = 0;
        for threshold in &active {
            appended += u64::from(
                append_observation(&mut tx, company_id, snapshot_id, threshold)
                    .await
                    .expect("record initial threshold side"),
            );
        }
        assert_eq!(appended, 9);
        for threshold in &active {
            assert!(
                !append_observation(&mut tx, company_id, snapshot_id, threshold)
                    .await
                    .expect("reconcile the same side idempotently")
            );
        }
        tx.commit().await.expect("commit threshold catalog");
        let event_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_threshold_crossing_events WHERE company_id=$1",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("count threshold history");
        assert_eq!(event_count, 9);
    }
}
