//! Postactivation runtime-policy observations. Flags never carry rollback authority.
use super::*;
use serde::Serialize;

#[derive(Clone, Deserialize, Serialize, sqlx::FromRow)]
pub(super) struct FrozenCriterion {
    id: Uuid,
    metric: String,
    comparator: String,
    threshold: f64,
    window_n: i32,
    scorer_version: Option<String>,
    revision: String,
}

pub(super) async fn freeze_criteria_tx(
    tx: &mut Transaction<'_, Postgres>,
    company: Uuid,
) -> Result<Value, (StatusCode, Json<Value>)> {
    let rows: Vec<FrozenCriterion> = sqlx::query_as("SELECT id,metric,comparator,threshold::float8 AS threshold,window_n,scorer_version,updated_at::text AS revision FROM company_eval_kill_criteria WHERE company_id=$1 AND enabled=true ORDER BY id LIMIT 101 FOR SHARE")
        .bind(company).fetch_all(&mut **tx).await.map_err(db_err)?;
    if rows.is_empty()
        || rows.len() > 100
        || rows.iter().any(|r| {
            !r.threshold.is_finite()
                || !matches!(
                    r.metric.as_str(),
                    "mean_score" | "finalize_rate" | "error_rate"
                )
                || !matches!(r.comparator.as_str(), "lt" | "lte" | "gt" | "gte")
                || r.window_n < 1
                || r.window_n > 100
                || !r
                    .scorer_version
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty())
        })
    {
        return Err(super::super::promotion_gates::gate_error("runtime_policy_kill_criteria_not_attributable", "Kill criteria must be enabled, company-owned, bounded and pinned to an explicit scorer revision", json!({})));
    }
    let dataset: String = sqlx::query_scalar("SELECT company_eval_dataset_content_hash($1)")
        .bind(company)
        .fetch_one(&mut **tx)
        .await
        .map_err(db_err)?;
    let criteria = serde_json::to_value(rows).map_err(db_err)?;
    Ok(
        json!({"schema":"hsm.company_os.runtime_policy_rollout_plan.v1", "criteria_snapshot_digest":runtime_policy_digest(&criteria), "dataset_content_hash":dataset, "criteria":criteria}),
    )
}

#[derive(Deserialize)]
pub(super) struct MonitorBody {
    expected_candidate_digest: String,
    expected_baseline_digest: String,
}

#[derive(sqlx::FromRow)]
struct ObservedEvaluation {
    id: Uuid,
    finished_at: chrono::DateTime<chrono::Utc>,
    scorer_version: Option<String>,
    dataset_content_hash: Option<String>,
    n_tasks: i32,
    mean_score: Option<f64>,
    finalize_rate: Option<f64>,
    error_rate: Option<f64>,
}

pub(super) async fn monitor_runtime_policy_version(
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Path((company, version)): Path<(Uuid, Uuid)>,
    Extension(admission): Extension<super::super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<MonitorBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let result =
        runtime_policy_monitor_inner(&st, &headers, company, version, &admission, body).await;
    if let Err((status, Json(error))) = &result {
        if status.is_client_error() {
            super::super::http_worker::record_governance_refusal(
                &st,
                company,
                &admission.actor,
                "runtime_policy_monitor_refused",
                "runtime_policy_version",
                version.to_string(),
                *status,
                error,
            )
            .await;
        }
    }
    result
}

async fn runtime_policy_monitor_inner(
    st: &ConsoleState,
    headers: &HeaderMap,
    company: Uuid,
    version: Uuid,
    admission: &super::super::http_api::VerifiedMutationAdmission,
    body: MonitorBody,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = &st.company_db else {
        return Err(no_db());
    };
    let mut tx = pool.begin().await.map_err(db_err)?;
    admission.require_company(company)?;
    super::super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company,
        super::super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    let (actor, governance) = super::super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        headers,
        admission,
        super::super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    let target: Option<(SqlxJson<Value>,SqlxJson<Value>,chrono::DateTime<chrono::Utc>)>=sqlx::query_as("SELECT policy,evidence,activated_at FROM runtime_policy_versions WHERE company_id=$1 AND id=$2 AND is_active=true FOR UPDATE")
        .bind(company).bind(version).fetch_optional(&mut *tx).await.map_err(db_err)?;
    let Some((policy, evidence, activated_at)) = target else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"active runtime policy generation not found"})),
        ));
    };
    let candidate = runtime_policy_digest(&policy.0);
    let baseline = evidence
        .0
        .pointer("/rollback/target_digest")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            super::super::promotion_gates::gate_error(
                "runtime_policy_monitor_baseline_missing",
                "Activation has no attributable baseline",
                json!({}),
            )
        })?
        .to_owned();
    if candidate != body.expected_candidate_digest || baseline != body.expected_baseline_digest {
        return Err(super::super::promotion_gates::gate_error("runtime_policy_monitor_generation_changed","Expected active candidate/baseline does not match this immutable activation generation",json!({})));
    }
    let plan = evidence.0.get("rollout").ok_or_else(|| {
        super::super::promotion_gates::gate_error(
            "runtime_policy_rollout_plan_missing",
            "This generation has no pre-registered rollout criteria; monitoring is unknown",
            json!({}),
        )
    })?;
    let criteria_json = plan.get("criteria").ok_or_else(|| {
        super::super::promotion_gates::gate_error(
            "runtime_policy_rollout_plan_missing",
            "Frozen criteria are missing",
            json!({}),
        )
    })?;
    let criteria_digest = runtime_policy_digest(criteria_json);
    if plan.get("criteria_snapshot_digest").and_then(Value::as_str)
        != Some(criteria_digest.as_str())
    {
        return Err(super::super::promotion_gates::gate_error(
            "runtime_policy_rollout_plan_changed",
            "Frozen criterion snapshot digest is invalid",
            json!({}),
        ));
    }
    let criteria: Vec<FrozenCriterion> =
        serde_json::from_value(criteria_json.clone()).map_err(db_err)?;
    if criteria.is_empty()
        || criteria.len() > 100
        || criteria.iter().any(|r| {
            !r.threshold.is_finite()
                || !(1..=100).contains(&r.window_n)
                || !matches!(
                    r.metric.as_str(),
                    "mean_score" | "finalize_rate" | "error_rate"
                )
                || !matches!(r.comparator.as_str(), "lt" | "lte" | "gt" | "gte")
                || !r
                    .scorer_version
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty())
        })
    {
        return Err(super::super::promotion_gates::gate_error(
            "runtime_policy_rollout_plan_invalid",
            "Frozen criteria are incomplete or unsupported",
            json!({}),
        ));
    }
    let baseline_id = evidence
        .0
        .pointer("/rollback/target_version_id")
        .and_then(Value::as_str)
        .map(Uuid::parse_str)
        .transpose()
        .map_err(db_err)?;
    let recomputed_baseline = if let Some(id) = baseline_id {
        let baseline_policy: Option<SqlxJson<Value>> = sqlx::query_scalar("SELECT policy FROM runtime_policy_versions WHERE company_id=$1 AND id=$2 AND is_active=false AND rolled_back_at IS NULL FOR SHARE")
            .bind(company).bind(id).fetch_optional(&mut *tx).await.map_err(db_err)?;
        baseline_policy
            .map(|p| runtime_policy_digest(&p.0))
            .ok_or_else(|| {
                super::super::promotion_gates::gate_error(
                    "runtime_policy_monitor_baseline_unavailable",
                    "The exact original baseline is unavailable",
                    json!({}),
                )
            })?
    } else {
        no_active_policy_digest()
    };
    if recomputed_baseline != baseline {
        return Err(super::super::promotion_gates::gate_error(
            "runtime_policy_monitor_baseline_changed",
            "The exact original baseline content no longer matches activation",
            json!({}),
        ));
    }
    let dataset: String = sqlx::query_scalar("SELECT company_eval_dataset_content_hash($1)")
        .bind(company)
        .fetch_one(&mut *tx)
        .await
        .map_err(db_err)?;
    let frozen_dataset = plan.get("dataset_content_hash").and_then(Value::as_str);
    let instrument_current = frozen_dataset == Some(dataset.as_str());
    let scorers = criteria
        .iter()
        .filter_map(|c| c.scorer_version.clone())
        .collect::<Vec<_>>();
    // The server chooses the latest window per frozen scorer. A caller cannot
    // cherry-pick a previously passing subset or supply metric/pass booleans.
    let runs: Vec<ObservedEvaluation> = sqlx::query_as("WITH ranked AS (SELECT id,candidate,scorer_version,dataset_content_hash,n_tasks,summary,mean_score::float8 AS mean_score,finalize_rate::float8 AS finalize_rate,error_rate::float8 AS error_rate,finished_at,row_number() OVER(PARTITION BY scorer_version ORDER BY finished_at DESC,id) AS position FROM company_eval_runs WHERE company_id=$1 AND candidate=$2 AND finished_at >= $3 AND scorer_version=ANY($4) AND summary->>'promotion_domain'='runtime_policy' AND summary->>'evaluation_kind'='rollout' AND summary->>'candidate_digest'=$2 AND summary->>'baseline_digest'=$5 AND summary->>'runtime_policy_version_id'=$6) SELECT id,finished_at,scorer_version,dataset_content_hash,n_tasks,mean_score,finalize_rate,error_rate FROM ranked WHERE position<=100 ORDER BY finished_at DESC,id")
        .bind(company).bind(&candidate).bind(activated_at).bind(&scorers).bind(&baseline).bind(version.to_string()).fetch_all(&mut *tx).await.map_err(db_err)?;
    let server_now: chrono::DateTime<chrono::Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(&mut *tx)
        .await
        .map_err(db_err)?;
    let evaluation_run_ids = runs.iter().map(|r| r.id).collect::<Vec<_>>();
    let mut findings = Vec::new();
    let mut any_unknown = false;
    let mut any_firing = false;
    for criterion in criteria {
        let window = runs
            .iter()
            .filter(|r| r.scorer_version == criterion.scorer_version)
            .take(criterion.window_n as usize)
            .collect::<Vec<_>>();
        let values = window
            .iter()
            .map(|r| match criterion.metric.as_str() {
                "mean_score" => r.mean_score,
                "finalize_rate" => r.finalize_rate,
                "error_rate" => r.error_rate,
                _ => None,
            })
            .collect::<Vec<_>>();
        let window_fresh = window.iter().all(|r| {
            r.finished_at <= server_now && r.finished_at >= server_now - chrono::Duration::hours(24)
        });
        let unknown = !window_fresh
            || !instrument_current
            || window.len() != criterion.window_n as usize
            || window.iter().any(|r| {
                r.n_tasks < 1 || r.dataset_content_hash.as_deref() != Some(dataset.as_str())
            })
            || values
                .iter()
                .any(|value| !value.is_some_and(f64::is_finite));
        let firing = !unknown
            && values
                .iter()
                .all(|value| match criterion.comparator.as_str() {
                    "lt" => value.unwrap() < criterion.threshold,
                    "lte" => value.unwrap() <= criterion.threshold,
                    "gt" => value.unwrap() > criterion.threshold,
                    "gte" => value.unwrap() >= criterion.threshold,
                    _ => false,
                });
        any_unknown |= unknown;
        any_firing |= firing;
        findings.push(json!({"criterion_id":criterion.id,"revision":criterion.revision,"metric":criterion.metric,"comparator":criterion.comparator,"threshold":criterion.threshold,"scorer_version":criterion.scorer_version,"observed_values":values,"window_fresh":window_fresh,"maximum_age_seconds":86400,"state":if unknown{"unknown"}else if firing{"firing"}else{"clear"},"evaluation_run_ids":window.iter().map(|r|r.id).collect::<Vec<_>>() }));
    }
    let state = if any_firing {
        "firing"
    } else if any_unknown {
        "unknown"
    } else {
        "clear"
    };
    let observed = json!({"criteria":findings,"frozen_dataset_content_hash":frozen_dataset,"current_dataset_content_hash":dataset,"instrument_current":instrument_current,"automatic_rollback":false,"candidate_digest":candidate,"baseline_digest":baseline,"runtime_policy_version_id":version});
    let id:Uuid=sqlx::query_scalar("INSERT INTO runtime_policy_rollout_observations(company_id,runtime_policy_version_id,candidate_digest,baseline_digest,criteria_snapshot_digest,evaluation_run_ids,state,observations,observed_by,governance) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) RETURNING id")
        .bind(company).bind(version).bind(&candidate).bind(&baseline).bind(&criteria_digest).bind(&evaluation_run_ids).bind(state).bind(SqlxJson(observed.clone())).bind(&actor).bind(SqlxJson(governance.clone())).fetch_one(&mut *tx).await.map_err(db_err)?;
    sqlx::query("INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,severity,origin) VALUES($1,$2,'runtime_policy_rollout_observed','runtime_policy_version',$3,$4,'high','system')")
        .bind(company).bind(&actor).bind(version.to_string()).bind(SqlxJson(super::super::work_package_governance::with_governance(json!({"observation_id":id,"state":state,"observation":observed}),&governance))).execute(&mut *tx).await.map_err(db_err)?;
    tx.commit().await.map_err(db_err)?;
    Ok(Json(
        json!({"observation_id":id,"state":state,"runtime_policy_version_id":version,"automatic_rollback":false}),
    ))
}
