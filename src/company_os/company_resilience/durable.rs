use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use sqlx::{FromRow, Postgres, Transaction};
use uuid::Uuid;

#[derive(Debug, FromRow)]
struct OperatingDefinitionsRow {
    attractor_definition: Option<Value>,
    minimum_viable_operating_set: Option<Value>,
    configuration_version: i64,
}

#[derive(Debug, FromRow)]
struct EpisodeRow {
    id: Uuid,
    kind: String,
    status: String,
    aggregate_version: i64,
    evidence_as_of: DateTime<Utc>,
    prior_regime: Option<String>,
    new_regime: Option<String>,
    affected_capabilities: Vec<String>,
    details: Value,
    opened_at: DateTime<Utc>,
    confirmed_at: Option<DateTime<Utc>>,
    closed_at: Option<DateTime<Utc>>,
    updated_at: DateTime<Utc>,
}

#[derive(Debug, FromRow)]
struct EpisodeHeadRow {
    event_count: i64,
    maximum_aggregate_version: Option<i64>,
    latest_event_at: Option<DateTime<Utc>>,
}

#[derive(Debug, FromRow)]
struct ExplicitEpisodeStateRow {
    has_confirmed_collapse: bool,
    has_confirmed_recovery: bool,
}

#[derive(Debug)]
pub(super) struct DurableResilienceObservation {
    definitions: OperatingDefinitionsRow,
    episodes: Vec<EpisodeRow>,
    episode_head: EpisodeHeadRow,
    explicit_state: ExplicitEpisodeStateRow,
}

pub(super) async fn load(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<DurableResilienceObservation, sqlx::Error> {
    let definitions = sqlx::query_as(
        r#"SELECT company.attractor_definition,
                  company.minimum_viable_operating_set,
                  COALESCE((
                      SELECT max(event.aggregate_version)
                        FROM company_configuration_events event
                       WHERE event.company_id=company.id
                  ),0)::bigint AS configuration_version
             FROM companies company
            WHERE company.id=$1"#,
    )
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await?;
    let episodes = sqlx::query_as(
        r#"SELECT id,kind,status,aggregate_version,evidence_as_of,
                  prior_regime,new_regime,affected_capabilities,details,
                  opened_at,confirmed_at,closed_at,updated_at
             FROM company_resilience_episodes
            WHERE company_id=$1
            ORDER BY updated_at DESC,id
            LIMIT 100"#,
    )
    .bind(company_id)
    .fetch_all(&mut **tx)
    .await?;
    let episode_head = sqlx::query_as(
        r#"SELECT count(*)::bigint AS event_count,
                  max(aggregate_version) AS maximum_aggregate_version,
                  max(created_at) AS latest_event_at
             FROM company_resilience_episode_events
            WHERE company_id=$1"#,
    )
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await?;
    // `episodes` above is capped (LIMIT 100 by updated_at) for the general
    // history feed; explicit collapse/recovery state must not depend on that
    // window, or an old confirmed collapse can fall out of view once enough
    // newer episodes (e.g. detector-opened overshoot rows) accumulate. This
    // dedicated, unbounded lookup is the source of truth for `explicit_state`.
    let explicit_state = sqlx::query_as(
        r#"SELECT
                  EXISTS(SELECT 1 FROM company_resilience_episodes
                          WHERE company_id=$1 AND kind='collapse' AND status='confirmed')
                    AS has_confirmed_collapse,
                  EXISTS(SELECT 1 FROM company_resilience_episodes
                          WHERE company_id=$1 AND kind='recovery' AND status='confirmed')
                    AS has_confirmed_recovery"#,
    )
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(DurableResilienceObservation {
        definitions,
        episodes,
        episode_head,
        explicit_state,
    })
}

pub(super) fn explicit_state(observation: &DurableResilienceObservation) -> Option<&'static str> {
    if observation.explicit_state.has_confirmed_collapse {
        return Some("collapsed");
    }
    if observation.explicit_state.has_confirmed_recovery {
        return Some("recovering");
    }
    None
}

pub(super) fn operating_model(observation: &DurableResilienceObservation) -> Value {
    json!({
        "schema":"company_operating_model.v1",
        "source":"company_configuration_aggregate",
        "configurationVersion":observation.definitions.configuration_version,
        "attractor":observation.definitions.attractor_definition,
        "minimumViableOperatingSet":observation.definitions.minimum_viable_operating_set,
        "companySpecific":observation.definitions.attractor_definition.is_some()
            || observation.definitions.minimum_viable_operating_set.is_some(),
        "authority":"company_configuration_owner",
        "changesExecution":false
    })
}

pub(super) fn episode_history(observation: &DurableResilienceObservation) -> Value {
    let episodes = observation
        .episodes
        .iter()
        .map(|episode| {
            json!({
                "id":episode.id,
                "kind":episode.kind,
                "status":episode.status,
                "aggregateVersion":episode.aggregate_version,
                "evidenceAsOf":episode.evidence_as_of,
                "priorRegime":episode.prior_regime,
                "newRegime":episode.new_regime,
                "affectedCapabilities":episode.affected_capabilities,
                "details":episode.details,
                "openedAt":episode.opened_at,
                "confirmedAt":episode.confirmed_at,
                "closedAt":episode.closed_at,
                "updatedAt":episode.updated_at
            })
        })
        .collect::<Vec<_>>();
    json!({
        "schema":"company_resilience_episode_history.v1",
        "appendOnly":true,
        "stateAuthority":"explicit_confirmed_episode_transitions",
        "metricCombinationsCanOnlyInfer":"collapse_risk",
        "episodes":episodes
    })
}

pub(super) fn company_minimum_operating_set(
    observation: &DurableResilienceObservation,
) -> Option<&Value> {
    observation
        .definitions
        .minimum_viable_operating_set
        .as_ref()
}

pub(super) fn company_attractor_definition(
    observation: &DurableResilienceObservation,
) -> Option<&Value> {
    observation.definitions.attractor_definition.as_ref()
}

pub(super) fn configuration_version(observation: &DurableResilienceObservation) -> i64 {
    observation.definitions.configuration_version
}

pub(super) fn episode_stream_head(observation: &DurableResilienceObservation) -> Value {
    json!({
        "stream":"company_resilience_episode_events",
        "eventCount":observation.episode_head.event_count,
        "maximumAggregateVersion":observation.episode_head.maximum_aggregate_version,
        "latestEventAt":observation.episode_head.latest_event_at
    })
}

#[cfg(test)]
pub(super) fn test_observation(
    explicit_episode: Option<(&str, &str)>,
) -> DurableResilienceObservation {
    let now = Utc::now();
    let episodes = explicit_episode
        .map(|(kind, status)| {
            vec![EpisodeRow {
                id: Uuid::new_v4(),
                kind: kind.to_string(),
                status: status.to_string(),
                aggregate_version: 2,
                evidence_as_of: now,
                prior_regime: None,
                new_regime: None,
                affected_capabilities: vec!["truthful_state".to_string()],
                details: json!({}),
                opened_at: now,
                confirmed_at: Some(now),
                closed_at: None,
                updated_at: now,
            }]
        })
        .unwrap_or_default();
    DurableResilienceObservation {
        definitions: OperatingDefinitionsRow {
            attractor_definition: None,
            minimum_viable_operating_set: None,
            configuration_version: 1,
        },
        episodes,
        episode_head: EpisodeHeadRow {
            event_count: i64::from(explicit_episode.is_some()),
            maximum_aggregate_version: explicit_episode.map(|_| 2),
            latest_event_at: explicit_episode.map(|_| now),
        },
        explicit_state: ExplicitEpisodeStateRow {
            has_confirmed_collapse: matches!(explicit_episode, Some(("collapse", "confirmed"))),
            has_confirmed_recovery: matches!(explicit_episode, Some(("recovery", "confirmed"))),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::{types::Json as SqlxJson, PgPool};

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn operating_definitions_survive_configuration_replay_without_drift(pool: PgPool) {
        let company_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO companies(id,slug,display_name) VALUES($1,$2,'Operating model replay')",
        )
        .bind(company_id)
        .bind(format!("operating-model-replay-{company_id}"))
        .execute(&pool)
        .await
        .unwrap();
        let attractor = json!({
            "schema":"company_attractor_definition.v1",
            "definitionId":Uuid::new_v4(),
            "name":"Reliable profitable operation",
            "regimeId":"reliable-growth",
            "desiredConditions":[{
                "id":"positive-margin","description":"Margin remains positive",
                "evidenceSource":"finance.margin"
            }],
            "stabilityCriteria":[{
                "id":"margin-window","description":"Margin is stable for 30 days",
                "evidenceSource":"finance.margin_30d"
            }]
        });
        let minimum = json!({
            "schema":"company_minimum_viable_operating_set.v1",
            "definitionId":Uuid::new_v4(),
            "name":"Minimum governed operation",
            "capabilities":[{
                "id":"truthful-state","requiredStatus":"available",
                "evidenceSource":"company.snapshot"
            }],
            "recoveryObjectives":[{
                "capabilityId":"truthful-state","objective":"Restore within one hour",
                "evidenceSource":"company.recovery_receipt"
            }]
        });
        super::super::validate_attractor_definition(&attractor).unwrap();
        super::super::validate_minimum_operating_set(&minimum).unwrap();
        sqlx::query(
            r#"UPDATE companies
                  SET attractor_definition=$2,minimum_viable_operating_set=$3,updated_at=now()
                WHERE id=$1"#,
        )
        .bind(company_id)
        .bind(SqlxJson(attractor.clone()))
        .bind(SqlxJson(minimum.clone()))
        .execute(&pool)
        .await
        .unwrap();

        let (snapshot, version): (SqlxJson<Value>, i64) =
            sqlx::query_as("SELECT snapshot,aggregate_version FROM company_replay_company($1)")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(version >= 2);
        assert_eq!(snapshot.0["attractor_definition"], attractor);
        assert_eq!(snapshot.0["minimum_viable_operating_set"], minimum);
        let (has_drift, drift_kind): (bool, String) = sqlx::query_as(
            "SELECT has_drift,drift_kind FROM company_configuration_projection_drift($1)",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(!has_drift);
        assert_eq!(drift_kind, "in_sync");
    }
}
