//! Automatic, advisory attractor-distance, convergence, and stability evidence.
//!
//! This module observes the company-authored measurable attractor definition
//! and canonical Company OS read model. It only appends measurements; it never
//! opens episodes or changes admission, policy, work, routing, or recovery.

use chrono::{DateTime, Duration, Utc};
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, FromRow, PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::attractor_semantics::{self, Direction};
use super::definitions::{
    parse_measurable_attractor_definition, ComparisonOperator, MeasurableAttractorDefinition,
    MeasurableCondition,
};

#[derive(Clone, Debug, FromRow)]
struct MeasurementRow {
    definition_id: Uuid,
    configuration_version: i64,
    observed_at: DateTime<Utc>,
    normalized_distance: Option<f64>,
    convergence_velocity_per_hour: Option<f64>,
    convergence_status: String,
    basin_status: String,
    stability_status: String,
    stable_observation_count: i64,
    completeness: String,
    payload: Value,
}

#[derive(Debug, FromRow)]
struct MeasurementHeadRow {
    event_count: i64,
    latest_observed_at: Option<DateTime<Utc>>,
    latest_recorded_at: Option<DateTime<Utc>>,
}

#[derive(Debug)]
pub(super) struct AttractorObservation {
    measurements: Vec<MeasurementRow>,
    head: MeasurementHeadRow,
}

#[derive(Debug)]
struct ConditionEvaluation {
    results: Vec<Value>,
    all_observed: bool,
    all_satisfied: bool,
    normalized_distance: Option<f64>,
}

pub(super) async fn load(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<AttractorObservation, sqlx::Error> {
    let measurements = sqlx::query_as(
        r#"SELECT definition_id,configuration_version,observed_at,
                  normalized_distance,convergence_velocity_per_hour,
                  convergence_status,basin_status,stability_status,
                  stable_observation_count,completeness,payload
             FROM company_attractor_measurements
            WHERE company_id=$1
            ORDER BY observed_at DESC,id DESC
            LIMIT 200"#,
    )
    .bind(company_id)
    .fetch_all(&mut **tx)
    .await?;
    let head = sqlx::query_as(
        r#"SELECT count(*)::bigint AS event_count,
                  max(observed_at) AS latest_observed_at,
                  max(recorded_at) AS latest_recorded_at
             FROM company_attractor_measurements
            WHERE company_id=$1"#,
    )
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(AttractorObservation { measurements, head })
}

async fn load_measurement_window(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    definition: &MeasurableAttractorDefinition,
    configuration_version: i64,
    as_of: DateTime<Utc>,
) -> Result<Vec<MeasurementRow>, sqlx::Error> {
    let policy = &definition.measurement_policy;
    let maximum_window_seconds = policy
        .convergence_window_seconds
        .max(policy.stability_window_seconds);
    let maximum_samples = (maximum_window_seconds / policy.sample_interval_seconds + 1).min(10_000);
    sqlx::query_as(
        r#"SELECT definition_id,configuration_version,observed_at,
                  normalized_distance,convergence_velocity_per_hour,
                  convergence_status,basin_status,stability_status,
                  stable_observation_count,completeness,payload
             FROM company_attractor_measurements
            WHERE company_id=$1 AND definition_id=$2 AND configuration_version=$3
              AND observed_at >= $4
            ORDER BY observed_at DESC,id DESC
            LIMIT $5"#,
    )
    .bind(company_id)
    .bind(definition.definition_id)
    .bind(configuration_version)
    .bind(as_of - Duration::seconds(maximum_window_seconds))
    .bind(maximum_samples)
    .fetch_all(&mut **tx)
    .await
}

fn provider_health_score(observation: &super::ResilienceObservation) -> Option<f64> {
    match super::records::provider_health(&observation.records) {
        "healthy" => Some(1.0),
        "stressed" => Some(0.75),
        "degraded" => Some(0.5),
        "unavailable" => Some(0.0),
        _ => None,
    }
}

pub(super) fn metric_value(
    metric: &str,
    observation: &super::ResilienceObservation,
) -> Option<f64> {
    let policy = observation.policy.as_ref();
    match metric {
        "capacity.budget_utilization" => policy.and_then(|policy| {
            policy
                .daily_budget_usd
                .and_then(|limit| (limit > 0.0).then_some(policy.spend_today_usd / limit))
        }),
        "capacity.execution_utilization" => policy.and_then(|policy| {
            (policy.max_concurrent_runs > 0).then_some(
                policy.occupied_task_slots as f64 / f64::from(policy.max_concurrent_runs),
            )
        }),
        "feedback.blocking_7d_count" => Some(observation.feedback.blocking_feedback_7d as f64),
        "feedback.pending_policy_proposals" => {
            Some(observation.feedback.pending_policy_proposals as f64)
        }
        "memory.bytes" => Some(observation.memory.memory_bytes as f64),
        "memory.bytes_added_7d" => Some(observation.memory.bytes_added_7d as f64),
        "memory.entries" => Some(observation.memory.memory_entries as f64),
        "memory.entries_added_7d" => Some(observation.memory.entries_added_7d as f64),
        "projection.drifted_aggregate_count" => Some(observation.drift.drifted_aggregates as f64),
        "provider.health_score" => provider_health_score(observation),
        "quality.minimum_threshold_distance" => observation
            .thresholds
            .iter()
            .filter(|threshold| threshold.family == "quality")
            .filter_map(super::thresholds::ActiveThreshold::current_distance)
            .reduce(f64::min),
        "review.backlog_count" => Some(observation.work.human_review_backlog as f64),
        "review.oldest_age_hours" => observation.work.oldest_human_review_age_hours,
        "run.failed_24h_count" => Some(observation.work.failed_runs_24h as f64),
        "run.terminal_7d_count" => Some(observation.work.terminal_runs_7d as f64),
        "skill.active_agent_count" => Some(observation.skills.active_agents as f64),
        "skill.declared_agent_count" => {
            Some(observation.skills.active_agents_with_declared_capabilities as f64)
        }
        "task.blocked_count" => Some(observation.work.blocked_tasks as f64),
        "task.dependency_blocked_count" => Some(observation.work.dependency_blocked_tasks as f64),
        "task.oldest_open_age_hours" => observation.work.oldest_open_task_age_hours,
        "task.open_count" => Some(observation.work.open_tasks as f64),
        _ => None,
    }
}

fn evaluate_condition(condition: &MeasurableCondition, observed: Option<f64>) -> Value {
    let direction = match condition.operator {
        ComparisonOperator::Gte => Direction::Gte,
        ComparisonOperator::Lte => Direction::Lte,
    };
    let semantics = attractor_semantics::evaluate_condition(
        direction,
        observed,
        condition.target,
        condition.tolerance,
    );
    json!({
        "id":condition.id,
        "description":condition.description,
        "evidenceSource":condition.evidence_source,
        "metric":condition.metric,
        "operator":match condition.operator { ComparisonOperator::Gte=>"gte", ComparisonOperator::Lte=>"lte" },
        "target":condition.target,
        "tolerance":condition.tolerance,
        "weight":condition.weight,
        "observedValue":observed,
        "satisfied":semantics.satisfied,
        "normalizedViolation":semantics.normalized_violation
    })
}

fn evaluate_conditions(
    conditions: &[MeasurableCondition],
    observation: &super::ResilienceObservation,
) -> ConditionEvaluation {
    let results = conditions
        .iter()
        .map(|condition| {
            evaluate_condition(condition, metric_value(&condition.metric, observation))
        })
        .collect::<Vec<_>>();
    let all_observed = results
        .iter()
        .all(|result| result["observedValue"].as_f64().is_some());
    let all_satisfied = all_observed
        && results
            .iter()
            .all(|result| result["satisfied"].as_bool() == Some(true));
    let normalized_distance = all_observed.then(|| {
        let weighted = conditions
            .iter()
            .zip(&results)
            .map(|(condition, result)| {
                condition.weight * result["normalizedViolation"].as_f64().unwrap_or(0.0)
            })
            .sum::<f64>();
        let total_weight = conditions
            .iter()
            .map(|condition| condition.weight)
            .sum::<f64>();
        weighted / total_weight
    });
    ConditionEvaluation {
        results,
        all_observed,
        all_satisfied,
        normalized_distance,
    }
}

fn build_measurement(
    definition: &MeasurableAttractorDefinition,
    configuration_version: i64,
    as_of: DateTime<Utc>,
    database_snapshot: &str,
    observation: &super::ResilienceObservation,
    prior: &[MeasurementRow],
) -> Value {
    let desired = evaluate_conditions(&definition.desired_conditions, observation);
    let stability = evaluate_conditions(&definition.stability_criteria, observation);
    let complete = desired.all_observed && stability.all_observed;
    let basin_status = match desired.normalized_distance {
        None => "unknown",
        Some(distance) if distance <= definition.measurement_policy.basin_radius => "inside",
        Some(_) => "outside",
    };
    let convergence_cutoff =
        as_of - Duration::seconds(definition.measurement_policy.convergence_window_seconds);
    // `prior` is ordered newest-first (observed_at DESC), so the first match
    // in iteration order is the chronologically nearest prior measurement.
    let previous = prior.iter().find(|measurement| {
        measurement.definition_id == definition.definition_id
            && measurement.configuration_version == configuration_version
            && measurement.observed_at >= convergence_cutoff
            && measurement.normalized_distance.is_some()
    });
    let (previous_distance, velocity) = match (desired.normalized_distance, previous) {
        (Some(current), Some(previous)) => {
            let elapsed_hours =
                (as_of - previous.observed_at).num_milliseconds().max(1) as f64 / 3_600_000.0;
            (
                previous.normalized_distance,
                previous
                    .normalized_distance
                    .map(|prior_distance| (current - prior_distance) / elapsed_hours),
            )
        }
        _ => (None, None),
    };
    let convergence_status = attractor_semantics::convergence_status(
        velocity,
        definition.measurement_policy.convergence_epsilon_per_hour,
    );
    let stability_eligible =
        complete && desired.all_satisfied && stability.all_satisfied && basin_status == "inside";
    let stability_cutoff =
        as_of - Duration::seconds(definition.measurement_policy.stability_window_seconds);
    let mut stable_observation_count = i64::from(stability_eligible);
    let mut earliest_stable_at = stability_eligible.then_some(as_of);
    if stability_eligible {
        for measurement in prior.iter().filter(|measurement| {
            measurement.definition_id == definition.definition_id
                && measurement.configuration_version == configuration_version
                && measurement.observed_at >= stability_cutoff
        }) {
            if measurement.payload["stabilityEligible"].as_bool() != Some(true) {
                break;
            }
            stable_observation_count += 1;
            earliest_stable_at = Some(measurement.observed_at);
        }
    }
    let stable_span_seconds = earliest_stable_at
        .map(|earliest| (as_of - earliest).num_seconds().max(0))
        .unwrap_or(0);
    let window_covered = stable_span_seconds
        .saturating_add(definition.measurement_policy.sample_interval_seconds)
        >= definition.measurement_policy.stability_window_seconds;
    let stability_status = attractor_semantics::stability_status(
        complete,
        stability_eligible,
        stable_observation_count,
        definition.measurement_policy.minimum_stable_observations,
        stable_span_seconds,
        definition.measurement_policy.sample_interval_seconds,
        definition.measurement_policy.stability_window_seconds,
    );
    json!({
        "schema":"company_attractor_measurement.v1",
        "definitionSchema":definition.schema,
        "definitionId":definition.definition_id,
        "configurationVersion":configuration_version,
        "regimeId":definition.regime_id,
        "attractorName":definition.name,
        "observedAt":as_of,
        "databaseSnapshot":database_snapshot,
        "advisoryOnly":true,
        "opensEpisode":false,
        "changesExecution":false,
        "measurementPolicy":{
            "sampleIntervalSeconds":definition.measurement_policy.sample_interval_seconds,
            "convergenceWindowSeconds":definition.measurement_policy.convergence_window_seconds,
            "stabilityWindowSeconds":definition.measurement_policy.stability_window_seconds,
            "minimumStableObservations":definition.measurement_policy.minimum_stable_observations,
            "basinRadius":definition.measurement_policy.basin_radius,
            "convergenceEpsilonPerHour":definition.measurement_policy.convergence_epsilon_per_hour
        },
        "completeness":if complete {"complete"} else {"partial"},
        "desiredConditionResults":desired.results,
        "stabilityCriterionResults":stability.results,
        "normalizedDistance":desired.normalized_distance,
        "previousDistance":previous_distance,
        "convergenceVelocityPerHour":velocity,
        "convergenceStatus":convergence_status,
        "basinStatus":basin_status,
        "stabilityEligible":stability_eligible,
        "stableObservationCount":stable_observation_count,
        "stableSpanSeconds":stable_span_seconds,
        "stabilityWindowCovered":window_covered,
        "stabilityStatus":stability_status,
        "samplingBoundary":"supervised_periodic_observation_can_miss_between_tick_excursions"
    })
}

async fn reconcile_company(pool: &PgPool, company_id: Uuid) -> Result<u64, sqlx::Error> {
    // REPEATABLE READ (not the shared begin_tenant_transaction's default READ
    // COMMITTED) so every load_observation/measurement-window query in this
    // transaction sees one coherent snapshot, matching what the persisted
    // `databaseSnapshot` (pg_current_snapshot) implies to readers. This must
    // be the first statement in the transaction, before company_set_tenant_context.
    let mut tx = pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
        .execute(&mut *tx)
        .await?;
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtext('hsm.company-attractor-measurement.v1'),hashtext($1::text))",
    )
    .bind(company_id)
    .execute(&mut *tx)
    .await?;
    let definition_row: Option<(SqlxJson<Value>, i64)> = sqlx::query_as(
        r#"SELECT company.attractor_definition,
                  COALESCE((SELECT max(event.aggregate_version)
                              FROM company_configuration_events event
                             WHERE event.company_id=company.id),0)::bigint
             FROM companies company
            WHERE company.id=$1 AND company.attractor_definition IS NOT NULL"#,
    )
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((definition_json, configuration_version)) = definition_row else {
        tx.commit().await?;
        return Ok(0);
    };
    let definition =
        parse_measurable_attractor_definition(&definition_json.0).map_err(sqlx::Error::Protocol)?;
    let Some(definition) = definition else {
        tx.commit().await?;
        return Ok(0);
    };
    let as_of: DateTime<Utc> = sqlx::query_scalar("SELECT transaction_timestamp()")
        .fetch_one(&mut *tx)
        .await?;
    let last_observed_at: Option<DateTime<Utc>> = sqlx::query_scalar(
        r#"SELECT max(observed_at) FROM company_attractor_measurements
            WHERE company_id=$1 AND definition_id=$2 AND configuration_version=$3"#,
    )
    .bind(company_id)
    .bind(definition.definition_id)
    .bind(configuration_version)
    .fetch_one(&mut *tx)
    .await?;
    if last_observed_at.is_some_and(|last| {
        as_of - last < Duration::seconds(definition.measurement_policy.sample_interval_seconds)
    }) {
        tx.commit().await?;
        return Ok(0);
    }
    let database_snapshot: String = sqlx::query_scalar("SELECT pg_current_snapshot()::text")
        .fetch_one(&mut *tx)
        .await?;
    let observation = super::load_observation(&mut tx, company_id).await?;
    let measurement_window = load_measurement_window(
        &mut tx,
        company_id,
        &definition,
        configuration_version,
        as_of,
    )
    .await?;
    let payload = build_measurement(
        &definition,
        configuration_version,
        as_of,
        &database_snapshot,
        &observation,
        &measurement_window,
    );
    let bucket = as_of
        .timestamp()
        .div_euclid(definition.measurement_policy.sample_interval_seconds);
    let idempotency_key = format!(
        "attractor-measurement:{}:{configuration_version}:{bucket}",
        definition.definition_id
    );
    let result = sqlx::query(
        r#"INSERT INTO company_attractor_measurements(
             company_id,definition_id,configuration_version,observed_at,
             sample_interval_seconds,normalized_distance,previous_distance,
             convergence_velocity_per_hour,convergence_status,basin_status,
             stability_status,stable_observation_count,completeness,payload,
             idempotency_key
           ) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15)
           ON CONFLICT(company_id,idempotency_key) DO NOTHING"#,
    )
    .bind(company_id)
    .bind(definition.definition_id)
    .bind(configuration_version)
    .bind(as_of)
    .bind(definition.measurement_policy.sample_interval_seconds)
    .bind(payload["normalizedDistance"].as_f64())
    .bind(payload["previousDistance"].as_f64())
    .bind(payload["convergenceVelocityPerHour"].as_f64())
    .bind(
        payload["convergenceStatus"]
            .as_str()
            .unwrap_or("insufficient_evidence"),
    )
    .bind(payload["basinStatus"].as_str().unwrap_or("unknown"))
    .bind(
        payload["stabilityStatus"]
            .as_str()
            .unwrap_or("insufficient_evidence"),
    )
    .bind(payload["stableObservationCount"].as_i64().unwrap_or(0))
    .bind(payload["completeness"].as_str().unwrap_or("partial"))
    .bind(SqlxJson(payload.clone()))
    .bind(idempotency_key)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(result.rows_affected())
}

pub(crate) async fn reconcile_measurements(
    pool: &PgPool,
    company_limit: i64,
) -> Result<u64, sqlx::Error> {
    if !(1..=1_000).contains(&company_limit) {
        return Err(sqlx::Error::Protocol(
            "attractor measurement company limit must be between 1 and 1000".into(),
        ));
    }
    let company_ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM companies WHERE attractor_definition->>'schema'='company_attractor_definition.v2' ORDER BY id LIMIT $1",
    )
    .bind(company_limit)
    .fetch_all(pool)
    .await?;
    let mut appended = 0;
    for company_id in company_ids {
        // A single company's parse/SQL error must not abort measurement for
        // every company ordered after it on this tick; log with the company
        // id and keep reconciling the rest of the batch.
        match reconcile_company(pool, company_id).await {
            Ok(count) => appended += count,
            Err(error) => tracing::warn!(
                target: "hsm.company_resilience",
                %company_id,
                %error,
                "attractor measurement reconciliation failed for company"
            ),
        }
    }
    Ok(appended)
}

pub(super) fn report(
    observation: &AttractorObservation,
    active_definition: Option<&Value>,
    configuration_version: i64,
    as_of: DateTime<Utc>,
) -> Value {
    let measurable_definition = active_definition.and_then(|definition| {
        parse_measurable_attractor_definition(definition)
            .ok()
            .flatten()
    });
    let latest_current = measurable_definition.as_ref().and_then(|definition| {
        observation.measurements.iter().find(|measurement| {
            measurement.definition_id == definition.definition_id
                && measurement.configuration_version == configuration_version
        })
    });
    let freshness = match (measurable_definition.as_ref(), latest_current) {
        (None, _) => json!({"status":"not_applicable"}),
        (Some(definition), None) => json!({
            "status":"not_observed",
            "maximumAgeSeconds":definition.measurement_policy.sample_interval_seconds.saturating_mul(2)
        }),
        (Some(definition), Some(measurement)) => {
            let age_seconds = (as_of - measurement.observed_at).num_seconds().max(0);
            let maximum_age_seconds = definition
                .measurement_policy
                .sample_interval_seconds
                .saturating_mul(2);
            json!({
                "status":if age_seconds<=maximum_age_seconds {"current"} else {"stale"},
                "observedAt":measurement.observed_at,
                "ageSeconds":age_seconds,
                "maximumAgeSeconds":maximum_age_seconds
            })
        }
    };
    json!({
        "schema":"company_attractor_dynamics.v1",
        "advisoryOnly":true,
        "automaticMeasurementAvailable":true,
        "measurementEnabled":measurable_definition.is_some(),
        "activeDefinitionSchema":active_definition.and_then(|definition| definition.get("schema")),
        "activeConfigurationVersion":configuration_version,
        "latestCurrent":latest_current.map(|measurement| &measurement.payload),
        "freshness":freshness,
        "history":observation.measurements.iter().map(|measurement| json!({
            "definitionId":measurement.definition_id,
            "configurationVersion":measurement.configuration_version,
            "observedAt":measurement.observed_at,
            "normalizedDistance":measurement.normalized_distance,
            "convergenceVelocityPerHour":measurement.convergence_velocity_per_hour,
            "convergenceStatus":measurement.convergence_status,
            "basinStatus":measurement.basin_status,
            "stabilityStatus":measurement.stability_status,
            "stableObservationCount":measurement.stable_observation_count,
            "completeness":measurement.completeness
        })).collect::<Vec<_>>(),
        "samplingBoundary":"supervised_periodic_observation_can_miss_between_tick_excursions",
        "historicalRowsNeverSubstituteForCurrentDefinition":true,
        "changesExecution":false
    })
}

pub(super) fn stream_head(observation: &AttractorObservation) -> Value {
    json!({
        "stream":"company_attractor_measurements",
        "eventCount":observation.head.event_count,
        "latestObservedAt":observation.head.latest_observed_at,
        "latestRecordedAt":observation.head.latest_recorded_at
    })
}

#[cfg(test)]
pub(super) fn test_empty() -> AttractorObservation {
    AttractorObservation {
        measurements: Vec::new(),
        head: MeasurementHeadRow {
            event_count: 0,
            latest_observed_at: None,
            latest_recorded_at: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use sqlx::PgPool;

    fn definition_value(definition_id: Uuid) -> Value {
        json!({
            "schema":"company_attractor_definition.v2",
            "definitionId":definition_id,
            "name":"Reliable delivery",
            "regimeId":"reliable-delivery",
            "desiredConditions":[{
                "id":"few-blockers","description":"No blocking tasks",
                "evidenceSource":"company_tasks","metric":"task.blocked_count",
                "operator":"lte","target":0.0,"tolerance":0.0,"weight":1.0
            }],
            "stabilityCriteria":[{
                "id":"no-drift","description":"Projection remains truthful",
                "evidenceSource":"projection_drift","metric":"projection.drifted_aggregate_count",
                "operator":"lte","target":0.0,"tolerance":0.0,"weight":1.0
            }],
            "measurementPolicy":{
                "sampleIntervalSeconds":15,"convergenceWindowSeconds":3600,
                "stabilityWindowSeconds":15,"minimumStableObservations":2,
                "basinRadius":0.0,"convergenceEpsilonPerHour":0.001
            }
        })
    }

    fn definition() -> MeasurableAttractorDefinition {
        parse_measurable_attractor_definition(&definition_value(Uuid::new_v4()))
            .unwrap()
            .unwrap()
    }

    #[test]
    fn distance_convergence_and_stability_are_evidence_bounded() {
        let definition = definition();
        let as_of = Utc.timestamp_opt(1_800_000_000, 0).unwrap();
        let observation = super::super::tests::observation();
        let prior_payload = json!({"stabilityEligible":true});
        let prior = vec![MeasurementRow {
            definition_id: definition.definition_id,
            configuration_version: 1,
            observed_at: as_of - Duration::seconds(15),
            normalized_distance: Some(1.0),
            convergence_velocity_per_hour: None,
            convergence_status: "insufficient_evidence".to_string(),
            basin_status: "outside".to_string(),
            stability_status: "unstable".to_string(),
            stable_observation_count: 0,
            completeness: "complete".to_string(),
            payload: prior_payload,
        }];
        let measurement =
            build_measurement(&definition, 1, as_of, "100:100:", &observation, &prior);
        assert_eq!(measurement["normalizedDistance"], 0.0);
        assert_eq!(measurement["convergenceStatus"], "converging");
        assert_eq!(measurement["stabilityStatus"], "stable");
        assert_eq!(measurement["changesExecution"], false);
        assert_eq!(measurement["opensEpisode"], false);
    }

    #[test]
    fn historical_measurement_never_substitutes_for_the_active_definition() {
        let as_of = Utc.timestamp_opt(1_800_000_000, 0).unwrap();
        let historical_definition_id = Uuid::new_v4();
        let active_definition = definition_value(Uuid::new_v4());
        let observation = AttractorObservation {
            measurements: vec![MeasurementRow {
                definition_id: historical_definition_id,
                configuration_version: 1,
                observed_at: as_of - Duration::seconds(15),
                normalized_distance: Some(0.0),
                convergence_velocity_per_hour: Some(0.0),
                convergence_status: "stationary".to_string(),
                basin_status: "inside".to_string(),
                stability_status: "stable".to_string(),
                stable_observation_count: 2,
                completeness: "complete".to_string(),
                payload: json!({"schema":"company_attractor_measurement.v1"}),
            }],
            head: MeasurementHeadRow {
                event_count: 1,
                latest_observed_at: Some(as_of - Duration::seconds(15)),
                latest_recorded_at: Some(as_of - Duration::seconds(15)),
            },
        };
        let projected = report(&observation, Some(&active_definition), 2, as_of);
        assert!(projected["latestCurrent"].is_null());
        assert_eq!(projected["history"].as_array().unwrap().len(), 1);
        assert_eq!(projected["freshness"]["status"], "not_observed");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn supervised_reconciler_appends_one_due_measurement_without_authority(pool: PgPool) {
        let company_id = Uuid::new_v4();
        let definition = json!({
            "schema":"company_attractor_definition.v2",
            "definitionId":Uuid::new_v4(),
            "name":"Reliable delivery",
            "regimeId":"reliable-delivery",
            "desiredConditions":[{
                "id":"few-blockers","description":"No blocking tasks",
                "evidenceSource":"company_tasks","metric":"task.blocked_count",
                "operator":"lte","target":0.0,"tolerance":0.0,"weight":1.0
            }],
            "stabilityCriteria":[{
                "id":"no-drift","description":"Projection remains truthful",
                "evidenceSource":"projection_drift","metric":"projection.drifted_aggregate_count",
                "operator":"lte","target":0.0,"tolerance":0.0,"weight":1.0
            }],
            "measurementPolicy":{
                "sampleIntervalSeconds":15,"convergenceWindowSeconds":3600,
                "stabilityWindowSeconds":15,"minimumStableObservations":2,
                "basinRadius":0.0,"convergenceEpsilonPerHour":0.001
            }
        });
        sqlx::query(
            "INSERT INTO companies(id,slug,display_name,attractor_definition) VALUES($1,$2,'Measured attractor',$3)",
        )
        .bind(company_id)
        .bind(format!("measured-attractor-{company_id}"))
        .bind(SqlxJson(definition))
        .execute(&pool)
        .await
        .expect("insert company with measurable attractor");
        sqlx::query(
            "INSERT INTO company_autonomy_policies(company_id,max_concurrent_runs,daily_budget_usd) VALUES($1,3,100)",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("insert policy");

        assert_eq!(reconcile_measurements(&pool, 10).await.unwrap(), 1);
        assert_eq!(reconcile_measurements(&pool, 10).await.unwrap(), 0);
        let row: (String, String, bool) = sqlx::query_as(
            "SELECT convergence_status,stability_status,(payload->>'changesExecution')::boolean FROM company_attractor_measurements WHERE company_id=$1",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("read automatic attractor measurement");
        assert_eq!(row.0, "insufficient_evidence");
        assert_eq!(row.1, "provisional");
        assert!(!row.2);
    }
}
