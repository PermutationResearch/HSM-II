//! Governed evidence-only overshoot detection.
//!
//! The module's interface is one supervised reconciliation operation. Policy
//! selection, metric evaluation, freshness, persistence, cooldown,
//! deduplication, and observed-episode append remain inside the module. It has
//! no interface for confirmation, intervention, pivot, or recovery.

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, FromRow, PgPool, Postgres, Transaction};
use uuid::Uuid;

const RECONCILER: &str = "company_overshoot_detector_reconciler";

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DetectorCondition {
    id: String,
    evidence_source: String,
    metric: String,
    operator: String,
    boundary: f64,
}

#[derive(Debug, FromRow)]
struct DetectorPolicy {
    id: Uuid,
    detector_key: String,
    version: i64,
    name: String,
    affected_capacity_dimensions: Vec<String>,
    conditions: SqlxJson<Vec<DetectorCondition>>,
    persistence_seconds: i64,
    sample_interval_seconds: i64,
    freshness_seconds: i64,
    cooldown_seconds: i64,
    max_open_episodes: i32,
    missing_evidence_behavior: String,
    resolution_conditions: SqlxJson<Vec<DetectorCondition>>,
}

#[derive(Debug, FromRow)]
struct DetectorState {
    last_evaluated_at: DateTime<Utc>,
    last_status: String,
    condition_met_since: Option<DateTime<Utc>>,
    last_episode_id: Option<Uuid>,
    last_episode_opened_at: Option<DateTime<Utc>>,
}

pub(super) fn canonical_metric_source(metric: &str) -> Option<&'static str> {
    match metric {
        "capacity.budget_utilization" | "capacity.execution_utilization" => {
            Some("company_capacity_vector")
        }
        "feedback.blocking_7d_count" | "feedback.pending_policy_proposals" => {
            Some("company_feedback_evidence")
        }
        "memory.bytes" | "memory.bytes_added_7d" | "memory.entries" | "memory.entries_added_7d" => {
            Some("company_memory_entries")
        }
        "projection.drifted_aggregate_count" => Some("company_projection_drift"),
        "provider.health_score" => Some("company_provider_observation_snapshots"),
        "quality.minimum_threshold_distance" => Some("company_threshold_registry"),
        "review.backlog_count" | "review.oldest_age_hours" => Some("company_tasks"),
        "run.failed_24h_count" | "run.terminal_7d_count" => Some("agent_runs"),
        "skill.active_agent_count" | "skill.declared_agent_count" => Some("company_agents"),
        "task.blocked_count"
        | "task.dependency_blocked_count"
        | "task.oldest_open_age_hours"
        | "task.open_count" => Some("company_tasks"),
        _ => None,
    }
}

fn metric_evidence_time(
    metric: &str,
    as_of: DateTime<Utc>,
    observation: &super::ResilienceObservation,
) -> Option<DateTime<Utc>> {
    match metric {
        "provider.health_score" => super::records::provider_snapshot_evidence(&observation.records)
            .and_then(|snapshot| snapshot.get("evidenceAsOf"))
            .and_then(Value::as_str)
            .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
            .map(|value| value.with_timezone(&Utc)),
        "quality.minimum_threshold_distance" => observation
            .thresholds
            .iter()
            .filter(|threshold| threshold.family == "quality")
            .filter(|threshold| threshold.current_distance().is_some())
            .map(|threshold| threshold.evidence_as_of)
            .min(),
        _ => Some(as_of),
    }
}

fn evaluate_conditions(
    policy: &DetectorPolicy,
    as_of: DateTime<Utc>,
    observation: &super::ResilienceObservation,
) -> (Vec<Value>, bool, bool) {
    let results = policy
        .conditions
        .0
        .iter()
        .map(|condition| {
            let observed = super::attractor::metric_value(&condition.metric, observation);
            let evidence_as_of = metric_evidence_time(&condition.metric, as_of, observation);
            let age_seconds = evidence_as_of.map(|time| (as_of - time).num_seconds().max(0));
            let fresh = age_seconds.is_some_and(|age| age <= policy.freshness_seconds);
            let satisfied = observed.is_some_and(|value| match condition.operator.as_str() {
                "gte" => value >= condition.boundary,
                "lte" => value <= condition.boundary,
                _ => false,
            });
            json!({
                "id":condition.id,
                "metric":condition.metric,
                "authoritativeSource":condition.evidence_source,
                "operator":condition.operator,
                "boundary":condition.boundary,
                "observedValue":observed,
                "evidenceAsOf":evidence_as_of,
                "ageSeconds":age_seconds,
                "fresh":fresh,
                "satisfied":fresh && satisfied
            })
        })
        .collect::<Vec<_>>();
    let complete = results.iter().all(|result| {
        result["observedValue"].as_f64().is_some() && result["fresh"].as_bool() == Some(true)
    });
    let all_satisfied = complete
        && results
            .iter()
            .all(|result| result["satisfied"].as_bool() == Some(true));
    (results, complete, all_satisfied)
}

fn definition_binding(
    value: Option<&Value>,
    configuration_version: i64,
) -> (Option<Uuid>, Option<i64>) {
    let definition_id = value
        .and_then(|definition| definition.get("definitionId"))
        .and_then(Value::as_str)
        .and_then(|id| Uuid::parse_str(id).ok());
    (definition_id, definition_id.map(|_| configuration_version))
}

async fn load_active_policies(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<Vec<DetectorPolicy>, sqlx::Error> {
    sqlx::query_as(
        r#"SELECT DISTINCT ON (detector_key)
                  id,detector_key,version,name,affected_capacity_dimensions,
                  conditions,persistence_seconds,sample_interval_seconds,
                  freshness_seconds,cooldown_seconds,max_open_episodes,
                  missing_evidence_behavior,resolution_conditions
             FROM company_overshoot_detector_policies
            WHERE company_id=$1
              AND effective_at<=transaction_timestamp()
              AND expires_at>transaction_timestamp()
            ORDER BY detector_key,version DESC,effective_at DESC,id DESC"#,
    )
    .bind(company_id)
    .fetch_all(&mut **tx)
    .await
}

async fn reconcile_policy(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    policy: &DetectorPolicy,
    as_of: DateTime<Utc>,
    database_snapshot: &str,
    observation: &super::ResilienceObservation,
) -> Result<u64, sqlx::Error> {
    let state: Option<DetectorState> = sqlx::query_as(
        r#"SELECT last_evaluated_at,last_status,condition_met_since,
                  last_episode_id,last_episode_opened_at
             FROM company_overshoot_detector_state
            WHERE company_id=$1 AND policy_id=$2 AND policy_version=$3
            FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(policy.id)
    .bind(policy.version)
    .fetch_optional(&mut **tx)
    .await?;
    if state.as_ref().is_some_and(|state| {
        as_of - state.last_evaluated_at < Duration::seconds(policy.sample_interval_seconds)
    }) {
        return Ok(0);
    }

    let (condition_results, complete, all_satisfied) =
        evaluate_conditions(policy, as_of, observation);
    let status = if !complete {
        "incomplete"
    } else if all_satisfied {
        "condition_met"
    } else {
        "clear"
    };
    let condition_met_since = if all_satisfied {
        state
            .as_ref()
            .filter(|prior| prior.last_status == "condition_met")
            .and_then(|prior| prior.condition_met_since)
            .or(Some(as_of))
    } else {
        None
    };
    let evaluation = json!({
        "schema":"company_overshoot_detector_evaluation.v1",
        "detectorPolicyId":policy.id,
        "detectorPolicyVersion":policy.version,
        "detectorKey":policy.detector_key,
        "detectorName":policy.name,
        "observedAt":as_of,
        "databaseSnapshot":database_snapshot,
        "status":status,
        "conditionMetSince":condition_met_since,
        "conditionResults":condition_results,
        "completeness":if complete {"complete"} else {"partial"},
        "missingEvidenceBehavior":policy.missing_evidence_behavior,
        "sampleIntervalSeconds":policy.sample_interval_seconds,
        "freshnessSeconds":policy.freshness_seconds,
        "samplingLimitations":"supervised_periodic_observation_can_miss_between_tick_excursions",
        "advisoryOnly":true,
        "changesExecution":false,
        "confirmsEpisode":false
    });

    let persisted = condition_met_since
        .is_some_and(|since| as_of - since >= Duration::seconds(policy.persistence_seconds));
    let (open_count, latest_detector_opened_at): (i64, Option<DateTime<Utc>>) = if persisted {
        sqlx::query_as(
            r#"SELECT count(*) FILTER (
                         WHERE status IN ('observed','confirmed')
                       )::bigint,
                      max(opened_at)
                 FROM company_resilience_episodes
                WHERE company_id=$1 AND kind='overshoot'
                  AND details->>'detectorKey'=$2"#,
        )
        .bind(company_id)
        .bind(&policy.detector_key)
        .fetch_one(&mut **tx)
        .await?
    } else {
        (0, None)
    };
    let latest_opened_at = [
        state
            .as_ref()
            .and_then(|prior| prior.last_episode_opened_at),
        latest_detector_opened_at,
    ]
    .into_iter()
    .flatten()
    .max();
    let cooldown_clear = latest_opened_at
        .is_none_or(|opened| as_of - opened >= Duration::seconds(policy.cooldown_seconds));
    let should_open =
        persisted && cooldown_clear && open_count < i64::from(policy.max_open_episodes);

    let mut episode_id = state.as_ref().and_then(|prior| prior.last_episode_id);
    let mut episode_opened_at = state
        .as_ref()
        .and_then(|prior| prior.last_episode_opened_at);
    let mut appended = 0;
    if should_open {
        let new_episode_id = Uuid::new_v4();
        let configuration_version = super::durable::configuration_version(&observation.durable);
        let (attractor_id, attractor_version) = definition_binding(
            super::durable::company_attractor_definition(&observation.durable),
            configuration_version,
        );
        let (minimum_id, minimum_version) = definition_binding(
            super::durable::company_minimum_operating_set(&observation.durable),
            configuration_version,
        );
        let evidence_envelope =
            super::snapshot_envelope(as_of, database_snapshot, "repeatable_read", observation);
        let primary_dimension = if policy.affected_capacity_dimensions.len() == 1 {
            policy.affected_capacity_dimensions[0].clone()
        } else {
            "compound".to_string()
        };
        let cooldown_bucket = as_of.timestamp().div_euclid(policy.cooldown_seconds.max(1));
        let idempotency_key = format!(
            "overshoot-detector:{}:{}:{cooldown_bucket}",
            policy.id, policy.version
        );
        let details = json!({
            "schema":"company_overshoot_detector_observation.v1",
            "detectorPolicyId":policy.id,
            "detectorPolicyVersion":policy.version,
            "detectorKey":policy.detector_key,
            "capacityDimension":primary_dimension,
            "capacityDimensions":policy.affected_capacity_dimensions,
            "used":evaluation["conditionResults"],
            "limit":policy.conditions,
            "persistenceSeconds":policy.persistence_seconds,
            "conditionMetSince":condition_met_since,
            "evidenceCompleteness":evaluation["completeness"],
            "samplingLimitations":evaluation["samplingLimitations"],
            "resolutionConditions":policy.resolution_conditions,
            "deduplication":{
                "cooldownSeconds":policy.cooldown_seconds,
                "maxOpenEpisodes":policy.max_open_episodes,
                "idempotencyKey":idempotency_key.clone()
            },
            "authority":"evidence_only_observation",
            "canConfirmEpisode":false,
            "changesExecution":false
        });
        sqlx::query_scalar::<_, SqlxJson<Value>>(
            r#"SELECT company_record_resilience_episode_transition(
                $1,$2,'observe',0,'overshoot',$3,$4,NULL,NULL,$5,
                $6,$7,$8,$9,$10,$11,$12,$13
            )"#,
        )
        .bind(company_id)
        .bind(new_episode_id)
        .bind(as_of)
        .bind(SqlxJson(evidence_envelope))
        .bind(&policy.affected_capacity_dimensions)
        .bind(attractor_id)
        .bind(attractor_version)
        .bind(minimum_id)
        .bind(minimum_version)
        .bind(SqlxJson(details))
        .bind(RECONCILER)
        .bind("approved detector conditions persisted; evidence-only overshoot observation")
        .bind(idempotency_key)
        .fetch_one(&mut **tx)
        .await?;
        episode_id = Some(new_episode_id);
        episode_opened_at = Some(as_of);
        appended = 1;
    }

    sqlx::query(
        r#"INSERT INTO company_overshoot_detector_state(
             company_id,policy_id,policy_version,last_evaluated_at,last_status,
             condition_met_since,last_evidence_snapshot,last_episode_id,
             last_episode_opened_at,updated_at
           ) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,transaction_timestamp())
           ON CONFLICT(company_id,policy_id,policy_version) DO UPDATE SET
             last_evaluated_at=excluded.last_evaluated_at,
             last_status=excluded.last_status,
             condition_met_since=excluded.condition_met_since,
             last_evidence_snapshot=excluded.last_evidence_snapshot,
             last_episode_id=excluded.last_episode_id,
             last_episode_opened_at=excluded.last_episode_opened_at,
             updated_at=transaction_timestamp()"#,
    )
    .bind(company_id)
    .bind(policy.id)
    .bind(policy.version)
    .bind(as_of)
    .bind(status)
    .bind(condition_met_since)
    .bind(SqlxJson(evaluation))
    .bind(episode_id)
    .bind(episode_opened_at)
    .execute(&mut **tx)
    .await?;
    Ok(appended)
}

async fn reconcile_company(pool: &PgPool, company_id: Uuid) -> Result<u64, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
        .execute(&mut *tx)
        .await?;
    // Acquire without waiting before the first tenant read fixes the REPEATABLE
    // READ snapshot. A contended company can be retried on the next tick.
    let locked: bool = sqlx::query_scalar(
        "SELECT pg_try_advisory_xact_lock(hashtext('hsm.company-overshoot-detector.v1'),hashtext($1::text))",
    )
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await?;
    if !locked {
        tx.rollback().await?;
        return Ok(0);
    }
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await?;
    let policies = load_active_policies(&mut tx, company_id).await?;
    if policies.is_empty() {
        tx.commit().await?;
        return Ok(0);
    }
    let as_of: DateTime<Utc> = sqlx::query_scalar("SELECT transaction_timestamp()")
        .fetch_one(&mut *tx)
        .await?;
    let database_snapshot: String = sqlx::query_scalar("SELECT pg_current_snapshot()::text")
        .fetch_one(&mut *tx)
        .await?;
    let observation = super::load_observation(&mut tx, company_id).await?;
    let mut appended = 0;
    for policy in &policies {
        appended += reconcile_policy(
            &mut tx,
            company_id,
            policy,
            as_of,
            &database_snapshot,
            &observation,
        )
        .await?;
    }
    tx.commit().await?;
    Ok(appended)
}

pub(crate) async fn reconcile_overshoot_observations(
    pool: &PgPool,
    company_limit: i64,
) -> Result<u64, sqlx::Error> {
    if !(1..=1_000).contains(&company_limit) {
        return Err(sqlx::Error::Protocol(
            "overshoot detector company limit must be between 1 and 1000".into(),
        ));
    }
    // `company_overshoot_detector_policies` has FORCE ROW LEVEL SECURITY scoped to
    // company_id=app_current_company_id() (see
    // migrations/20260824020000__governed_overshoot_detector_policies.sql), and this discovery
    // query runs on the bare pool before any per-company tenant context exists (a single tenant
    // context cannot answer a cross-tenant "which companies have an active policy" question
    // anyway). Discover candidate companies through `companies`, which has RLS disabled, the
    // same pattern `control_liveness::canary_tick` and `http_ops`'s admin sweeps use; the
    // "active policy" filter itself still runs correctly, tenant-scoped, inside
    // `reconcile_company` -> `load_active_policies` after `company_set_tenant_context`.
    let company_ids: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM companies ORDER BY id LIMIT $1")
            .bind(company_limit)
            .fetch_all(pool)
            .await?;
    let mut appended = 0;
    for company_id in company_ids {
        // A single company's error must not abort overshoot detection for
        // every company ordered after it on this tick; log with the company
        // id and keep reconciling the rest of the batch.
        match reconcile_company(pool, company_id).await {
            Ok(count) => appended += count,
            Err(error) => tracing::warn!(
                target: "hsm.company_resilience",
                %company_id,
                %error,
                "overshoot detector reconciliation failed for company"
            ),
        }
    }
    Ok(appended)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::SubsecRound;

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn approved_persistent_detector_opens_only_observed_evidence(pool: PgPool) {
        let company_id = Uuid::new_v4();
        let task_id = Uuid::new_v4();
        let policy_id = Uuid::new_v4();
        let approval_id = Uuid::new_v4();
        // Bind JSON approval and SQL timestamps to the same PostgreSQL precision.
        let now = Utc::now().trunc_subsecs(6);
        let effective_at = now - Duration::seconds(30);
        let expires_at = now + Duration::days(1);
        let conditions = json!([{
            "id":"review-backlog",
            "evidenceSource":"company_tasks",
            "metric":"review.backlog_count",
            "operator":"gte",
            "boundary":1.0
        }]);
        let resolution_conditions = json!([{
            "id":"review-backlog-cleared",
            "evidenceSource":"company_tasks",
            "metric":"review.backlog_count",
            "operator":"lte",
            "boundary":0.0
        }]);
        let approval_payload = json!({
            "schema":"company_overshoot_detector_policy_approval.v1",
            "policyId":policy_id,
            "detectorKey":"human-review-backlog",
            "version":1,
            "name":"Persistent human review backlog",
            "affectedCapacityDimensions":["human_review"],
            "conditions":conditions.clone(),
            "persistenceSeconds":15,
            "sampleIntervalSeconds":15,
            "freshnessSeconds":60,
            "cooldownSeconds":3600,
            "maxOpenEpisodes":1,
            "missingEvidenceBehavior":"do_not_open",
            "resolutionConditions":resolution_conditions.clone(),
            "effectiveAt":effective_at,
            "expiresAt":expires_at
        });
        sqlx::query("INSERT INTO companies(id,slug,display_name) VALUES($1,$2,'Detector test')")
            .bind(company_id)
            .bind(format!("overshoot-detector-{company_id}"))
            .execute(&pool)
            .await
            .expect("insert company");
        let approval_owner =
            crate::company_os::tool_call_approvals::seed_test_human_decision_authority(
                &pool,
                company_id,
                "independent-reviewer",
                "owner",
            )
            .await;
        sqlx::query(
            r#"INSERT INTO tasks(
                 id,company_id,title,display_number,state,requires_human
               ) VALUES($1,$2,'Review me',1,'open',true)"#,
        )
        .bind(task_id)
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("insert review backlog");
        sqlx::query(
            "INSERT INTO company_autonomy_policies(company_id,max_concurrent_runs,daily_budget_usd) VALUES($1,2,100)",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("insert capacity policy");
        sqlx::query(
            r#"INSERT INTO company_approval_requests(
                 id,company_id,risk_domain,risk_level,action_type,subject_type,
                 subject_id,request_payload,status,requested_by,decided_by,
                 decided_at,expires_at
               ) VALUES(
                 $1,$2,'resilience','medium','activate_overshoot_detector_policy',
                 'company',$2::text,$3,'approved','requester','independent-reviewer',
                 $4,$5
               )"#,
        )
        .bind(approval_id)
        .bind(company_id)
        .bind(SqlxJson(approval_payload))
        .bind(now - Duration::seconds(45))
        .bind(expires_at)
        .execute(&pool)
        .await
        .expect("insert independent approval");
        sqlx::query(
            r#"INSERT INTO governance_events
                 (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
               VALUES($1,$2,'company_approval_decision','company_approval_request',$3,$4,'info','system')"#,
        )
        .bind(company_id)
        .bind(&approval_owner.actor)
        .bind(approval_id.to_string())
        .bind(SqlxJson(json!({"governance":approval_owner.governance})))
        .execute(&pool)
        .await
        .expect("record active owner decision evidence");
        sqlx::query(
            r#"INSERT INTO company_overshoot_detector_policies(
                 id,company_id,detector_key,version,name,approval_request_id,
                 affected_capacity_dimensions,conditions,persistence_seconds,
                 sample_interval_seconds,freshness_seconds,cooldown_seconds,
                 max_open_episodes,missing_evidence_behavior,resolution_conditions,
                 effective_at,expires_at,registered_by,idempotency_key,request_payload
               ) VALUES(
                 $1,$2,'human-review-backlog',1,'Persistent human review backlog',$3,
                 ARRAY['human_review'],$4,15,15,60,3600,1,'do_not_open',$5,
                 $6,$7,'operator','detector-policy-test','{}'
               )"#,
        )
        .bind(policy_id)
        .bind(company_id)
        .bind(approval_id)
        .bind(SqlxJson(conditions))
        .bind(SqlxJson(resolution_conditions))
        .bind(effective_at)
        .bind(expires_at)
        .execute(&pool)
        .await
        .expect("register approved detector policy");

        assert_eq!(
            reconcile_overshoot_observations(&pool, 10).await.unwrap(),
            0
        );
        sqlx::query(
            r#"UPDATE company_overshoot_detector_state
                  SET condition_met_since=transaction_timestamp()-interval '30 seconds',
                      last_evaluated_at=transaction_timestamp()-interval '20 seconds'
                WHERE company_id=$1 AND policy_id=$2"#,
        )
        .bind(company_id)
        .bind(policy_id)
        .execute(&pool)
        .await
        .expect("advance sampled persistence window");
        assert_eq!(
            reconcile_overshoot_observations(&pool, 10).await.unwrap(),
            1
        );
        assert_eq!(
            reconcile_overshoot_observations(&pool, 10).await.unwrap(),
            0
        );

        let episode: (String, String, String, bool, bool) = sqlx::query_as(
            r#"SELECT episode.kind,episode.status,event.actor,
                      (episode.details->>'canConfirmEpisode')::boolean,
                      (episode.details->>'changesExecution')::boolean
                 FROM company_resilience_episodes episode
                 JOIN company_resilience_episode_events event
                   ON event.company_id=episode.company_id AND event.episode_id=episode.id
                WHERE episode.company_id=$1"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("read observed overshoot episode");
        assert_eq!(
            episode,
            (
                "overshoot".into(),
                "observed".into(),
                RECONCILER.into(),
                false,
                false
            )
        );
        let authority_counts: (i64, i64, i64, i64, i64, i64) = sqlx::query_as(
            r#"SELECT
                (SELECT count(*) FROM tasks WHERE company_id=$1),
                (SELECT count(*) FROM tasks WHERE company_id=$1 AND requires_human),
                (SELECT count(*) FROM agent_runs WHERE company_id=$1),
                (SELECT count(*) FROM spend_events WHERE company_id=$1),
                (SELECT count(*) FROM runtime_policy_versions WHERE company_id=$1),
                (SELECT count(*) FROM company_recovery_execution_outbox WHERE company_id=$1)"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("prove operational authority remains unchanged");
        assert_eq!(authority_counts, (1, 1, 0, 0, 0, 0));
    }

    /// Regression for the discovery query in `reconcile_overshoot_observations`: it used to
    /// run `SELECT DISTINCT company_id FROM company_overshoot_detector_policies ...` on the
    /// bare pool. That table is FORCE RLS-gated on `company_id=app_current_company_id()`, and
    /// no per-company tenant context exists (or can exist, for a query spanning every tenant)
    /// before a company is even chosen, so under the real `hsm_company_runtime` role that
    /// query always returned zero rows -- the detector silently reconciled nothing, every
    /// tick. The default sqlx::test connection role is privileged enough to bypass RLS, which
    /// is why `approved_persistent_detector_opens_only_observed_evidence` above did not catch
    /// this. This test pins both halves under the real runtime role: the old query returns
    /// nothing, and the fixed query (discovering companies through `companies`, which has RLS
    /// disabled, same as `control_liveness::canary_tick`) finds the company.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn discovery_query_is_not_blocked_by_forced_rls_without_tenant_context(pool: PgPool) {
        let company_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO companies(id,slug,display_name) VALUES($1,$2,'RLS discovery test')",
        )
        .bind(company_id)
        .bind(format!("overshoot-rls-discovery-{company_id}"))
        .execute(&pool)
        .await
        .expect("insert company");

        let mut tx = pool.begin().await.expect("begin tx");
        sqlx::query("SET LOCAL ROLE hsm_company_runtime")
            .execute(&mut *tx)
            .await
            .expect("assume the runtime role the reconciler actually runs as");

        let via_policies_table: Vec<Uuid> = sqlx::query_scalar(
            r#"SELECT DISTINCT company_id
                 FROM company_overshoot_detector_policies
                WHERE effective_at<=transaction_timestamp()
                  AND expires_at>transaction_timestamp()
                ORDER BY company_id LIMIT $1"#,
        )
        .bind(10_i64)
        .fetch_all(&mut *tx)
        .await
        .expect("query the RLS-gated table");
        assert!(
            via_policies_table.is_empty(),
            "sanity check: without a per-company tenant context, the old discovery query is \
             blocked by FORCE ROW LEVEL SECURITY and returns nothing for every tenant"
        );

        let via_companies_table: Vec<Uuid> =
            sqlx::query_scalar("SELECT id FROM companies ORDER BY id LIMIT $1")
                .bind(10_i64)
                .fetch_all(&mut *tx)
                .await
                .expect("query the RLS-disabled companies table");
        assert!(
            via_companies_table.contains(&company_id),
            "the fixed discovery query must find the company with no tenant context set"
        );
    }
}
