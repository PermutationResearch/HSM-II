//! Promotion experiment registry over held-out snapshots.
//!
//! Records candidate/baseline comparisons, held-out snapshot ids, metrics,
//! promotion decisions, and rollback evidence.

use axum::{
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{no_db, verify_company};

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/promotion-experiments",
            get(list_experiments).post(create_experiment),
        )
        .route(
            "/api/company/companies/:company_id/promotion-experiments/:experiment_id/promote",
            post(promote_experiment),
        )
        .route(
            "/api/company/companies/:company_id/promotion-experiments/:experiment_id/rollback",
            post(rollback_experiment),
        )
}

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    candidate_slug: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct CreateExperimentBody {
    pub candidate_slug: String,
    pub candidate_version: String,
    #[serde(default)]
    pub baseline_version: Option<String>,
    #[serde(default)]
    pub held_out_snapshot_ids: Vec<Uuid>,
    #[serde(default)]
    pub metrics: Value,
    #[serde(default)]
    pub decision: Value,
    #[serde(default)]
    pub rollback: Value,
}

#[derive(Debug, Deserialize)]
pub struct DecideBody {
    #[serde(default)]
    pub actor: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub metrics: Value,
    #[serde(default)]
    pub rollback: Value,
}

#[derive(sqlx::FromRow)]
struct PromotionExperimentGateRow {
    candidate_slug: String,
    candidate_version: String,
    baseline_version: Option<String>,
    status: String,
    held_out_snapshot_ids: Vec<Uuid>,
}

fn version_digest(candidate_slug: &str, version: &str) -> String {
    super::governed_effect::canonical_digest(&json!({
        "candidate_slug":candidate_slug,
        "version":version,
    }))
}

fn rollback_plan_present(rollback: &Value) -> bool {
    rollback.get("plan").is_some_and(|plan| match plan {
        Value::String(value) => !value.trim().is_empty(),
        Value::Array(values) => !values.is_empty(),
        Value::Object(values) => !values.is_empty(),
        _ => false,
    })
}

async fn require_registry_activation_evidence_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    experiment_id: Uuid,
    actor: &str,
    body: &DecideBody,
    experiment: &PromotionExperimentGateRow,
) -> Result<Value, (StatusCode, Json<Value>)> {
    if experiment.status != "candidate" {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"only a candidate experiment can be promoted"})),
        ));
    }
    let baseline_version = experiment.baseline_version.as_deref().ok_or_else(|| {
        super::promotion_gates::gate_error(
            "promotion_baseline_required",
            "An activation-capable experiment requires a rollback baseline",
            json!({}),
        )
    })?;
    if experiment.held_out_snapshot_ids.is_empty() {
        return Err(super::promotion_gates::gate_error(
            "promotion_held_out_snapshots_required",
            "Promotion requires at least one held-out snapshot",
            json!({}),
        ));
    }
    let snapshot_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_snapshots WHERE company_id=$1 AND id=ANY($2)",
    )
    .bind(company_id)
    .bind(&experiment.held_out_snapshot_ids)
    .fetch_one(&mut **tx)
    .await
    .map_err(internal)?;
    if snapshot_count != experiment.held_out_snapshot_ids.len() as i64 {
        return Err(super::promotion_gates::gate_error(
            "promotion_held_out_snapshot_mismatch",
            "Every held-out snapshot must exist in the same company",
            json!({"expected":experiment.held_out_snapshot_ids.len(),"found":snapshot_count}),
        ));
    }

    let eval_run_id = body
        .metrics
        .get("eval_run_id")
        .and_then(Value::as_str)
        .and_then(|value| Uuid::parse_str(value).ok())
        .ok_or_else(|| {
            super::promotion_gates::gate_error(
                "promotion_eval_run_required",
                "Promotion requires a server-recorded eval_run_id",
                json!({}),
            )
        })?;
    let eval: Option<(String, bool, i32)> = sqlx::query_as(
        "SELECT candidate,passed,n_tasks FROM company_eval_runs WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(eval_run_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)?;
    let Some((eval_candidate, eval_passed, eval_tasks)) = eval else {
        return Err(super::promotion_gates::gate_error(
            "promotion_eval_run_not_found",
            "The cited evaluation run does not exist in this company",
            json!({"eval_run_id":eval_run_id}),
        ));
    };
    if eval_candidate != experiment.candidate_version
        || !eval_passed
        || eval_tasks < experiment.held_out_snapshot_ids.len() as i32
    {
        return Err(super::promotion_gates::gate_error(
            "promotion_eval_run_not_eligible",
            "The exact candidate must pass enough held-out evaluation tasks",
            json!({
                "expected_candidate":experiment.candidate_version,
                "eval_candidate":eval_candidate,
                "passed":eval_passed,
                "n_tasks":eval_tasks,
                "held_out_snapshots":experiment.held_out_snapshot_ids.len(),
            }),
        ));
    }

    let proposer: Option<(String, Option<String>)> = sqlx::query_as(
        r#"SELECT actor,payload->>'proposer_principal_id'
             FROM governance_events
            WHERE company_id=$1 AND action='promotion_experiment_created'
              AND subject_type='promotion_experiment' AND subject_id=$2
              AND origin='system'
            ORDER BY created_at ASC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(experiment_id.to_string())
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)?;
    let Some((proposer_actor, proposer_principal_id)) = proposer else {
        return Err(super::promotion_gates::gate_error(
            "promotion_proposer_receipt_required",
            "Promotion requires the immutable experiment creation receipt",
            json!({}),
        ));
    };
    let proposer_principal_id = proposer_principal_id
        .and_then(|value| Uuid::parse_str(&value).ok())
        .ok_or_else(|| {
            super::promotion_gates::gate_error(
                "promotion_proposer_principal_required",
                "The creation receipt predates immutable proposer identity and cannot activate",
                json!({"proposer":proposer_actor}),
            )
        })?;
    let verifier_principal_id: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active'",
    )
    .bind(company_id)
    .bind(actor)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)?;
    let verifier_principal_id = verifier_principal_id.ok_or_else(|| {
        (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"active verifier principal identity required"})),
        )
    })?;
    let candidate_digest =
        version_digest(&experiment.candidate_slug, &experiment.candidate_version);
    let baseline_digest = version_digest(&experiment.candidate_slug, baseline_version);
    let rollback_target_digest = body
        .rollback
        .get("target_version")
        .and_then(Value::as_str)
        .map(|version| version_digest(&experiment.candidate_slug, version));
    super::promotion_gates::require_activation_evidence(
        super::promotion_gates::PromotionDomain::ExperimentRegistry,
        &super::promotion_gates::ActivationEvidence {
            candidate_digest,
            baseline_digest: Some(baseline_digest),
            proposer_principal_id,
            verifier_principal_id,
            held_out_evaluation: super::promotion_gates::EvidenceDisposition::Verified {
                receipt_id: eval_run_id,
            },
            // This registry changes only an inert experiment status. A domain
            // actuator must run its own canary gate before consuming it.
            canary: super::promotion_gates::EvidenceDisposition::NotApplicable {
                reason: "experiment registry status creates no runtime authority".into(),
            },
            rollback_target_digest,
            rollback_plan_present: rollback_plan_present(&body.rollback),
        },
    )
}

async fn create_experiment(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<CreateExperimentBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    if body.candidate_slug.trim().is_empty() || body.candidate_version.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "candidate_slug and candidate_version are required" })),
        ));
    }
    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let proposer_principal_id: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active'",
    )
    .bind(company_id)
    .bind(&actor)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let proposer_principal_id = proposer_principal_id.ok_or_else(|| {
        (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"active proposer principal identity required"})),
        )
    })?;
    let row = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"INSERT INTO company_promotion_experiments
           (company_id, candidate_slug, candidate_version, baseline_version,
            held_out_snapshot_ids, metrics, decision, rollback)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
           RETURNING row_to_json(company_promotion_experiments)::jsonb"#,
    )
    .bind(company_id)
    .bind(body.candidate_slug.trim())
    .bind(body.candidate_version.trim())
    .bind(body.baseline_version.as_deref())
    .bind(&body.held_out_snapshot_ids)
    .bind(SqlxJson(&body.metrics))
    .bind(SqlxJson(&body.decision))
    .bind(SqlxJson(&body.rollback))
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "promotion_experiment_created",
        "promotion_experiment",
        row.0.get("id").and_then(Value::as_str).unwrap_or_default(),
        json!({
            "candidate_slug": body.candidate_slug.trim(),
            "candidate_version": body.candidate_version.trim(),
            "baseline_version": body.baseline_version.as_deref(),
            "proposer_principal_id": proposer_principal_id,
        }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok(Json(json!({
        "schema": "hsm.company_os.promotion_experiment.create.v1",
        "experiment": row.0,
    })))
}

async fn list_experiments(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let limit = q.limit.unwrap_or(50).clamp(1, 500);
    let candidate_slug = q.candidate_slug.unwrap_or_default();
    let status = q.status.unwrap_or_default();
    let rows = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"SELECT row_to_json(e)::jsonb
           FROM company_promotion_experiments e
           WHERE e.company_id = $1
             AND ($2::text = '' OR e.candidate_slug = $2)
             AND ($3::text = '' OR e.status = $3)
           ORDER BY e.created_at DESC
           LIMIT $4"#,
    )
    .bind(company_id)
    .bind(candidate_slug)
    .bind(status)
    .bind(limit)
    .fetch_all(pool)
    .await
    .map_err(internal)?;
    let experiments: Vec<Value> = rows.into_iter().map(|r| r.0).collect();
    Ok(Json(json!({
        "schema": "hsm.company_os.promotion_experiment.list.v1",
        "experiments": experiments,
        "count": experiments.len(),
    })))
}

async fn promote_experiment(
    State(st): State<ConsoleState>,
    Path((company_id, experiment_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<DecideBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    decide_experiment(
        &st,
        &headers,
        &admission,
        company_id,
        experiment_id,
        "promoted",
        body,
    )
    .await
}

async fn rollback_experiment(
    State(st): State<ConsoleState>,
    Path((company_id, experiment_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<DecideBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    decide_experiment(
        &st,
        &headers,
        &admission,
        company_id,
        experiment_id,
        "rolled_back",
        body,
    )
    .await
}

async fn decide_experiment(
    st: &ConsoleState,
    headers: &HeaderMap,
    admission: &super::http_api::VerifiedMutationAdmission,
    company_id: Uuid,
    experiment_id: Uuid,
    status: &str,
    body: DecideBody,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    // Read-only precheck before the transaction opens, so it never needs a second connection.
    verify_company(pool, company_id).await?;
    let mut tx = pool.begin().await.map_err(internal)?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        headers,
        admission,
        super::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let experiment = sqlx::query_as::<_, PromotionExperimentGateRow>(
        r#"SELECT candidate_slug,candidate_version,baseline_version,status,held_out_snapshot_ids
             FROM company_promotion_experiments
            WHERE company_id=$1 AND id=$2
            FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(experiment_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({"error":"promotion experiment not found"})),
        )
    })?;
    let gate_verdict = if status == "promoted" {
        Some(
            require_registry_activation_evidence_tx(
                &mut tx,
                company_id,
                experiment_id,
                &actor,
                &body,
                &experiment,
            )
            .await?,
        )
    } else {
        if experiment.status != "promoted" {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({"error":"only a promoted experiment can be rolled back"})),
            ));
        }
        None
    };
    let claimed_actor = body.actor.clone();
    let decision = json!({
        "actor": actor.clone(),
        "claimed_actor": claimed_actor,
        "reason": body.reason,
        "decided_at": chrono::Utc::now().to_rfc3339(),
        "status": status,
        "activation_gate": gate_verdict.clone(),
        "runtime_authority_created": false,
    });
    let row = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"UPDATE company_promotion_experiments
           SET status = $3,
               metrics = company_promotion_experiments.metrics || $4,
               decision = company_promotion_experiments.decision || $5,
               rollback = company_promotion_experiments.rollback || $6,
               promoted_at = CASE WHEN $3 = 'promoted' THEN now() ELSE promoted_at END,
               rolled_back_at = CASE WHEN $3 = 'rolled_back' THEN now() ELSE rolled_back_at END
           WHERE company_id = $1 AND id = $2
           RETURNING row_to_json(company_promotion_experiments)::jsonb"#,
    )
    .bind(company_id)
    .bind(experiment_id)
    .bind(status)
    .bind(SqlxJson(&body.metrics))
    .bind(SqlxJson(&decision))
    .bind(SqlxJson(&body.rollback))
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    match row {
        Some(r) => {
            // The `decision` blob above records body.actor, which is caller-supplied.
            // The receipt binds the identity the transaction actually revalidated, so
            // the authenticated trace cannot be rewritten by the request body.
            super::tool_catalog::record_governed_receipt_tx(
                &mut tx,
                company_id,
                &actor,
                match status {
                    "promoted" => "promotion_experiment_promoted",
                    "rolled_back" => "promotion_experiment_rolled_back",
                    _ => "promotion_experiment_decided",
                },
                "promotion_experiment",
                &experiment_id.to_string(),
                json!({
                    "status": status,
                    "authenticated_actor": actor.clone(),
                    "claimed_actor": decision.get("claimed_actor"),
                    "activation_gate": gate_verdict.clone(),
                    "runtime_authority_created": false,
                }),
                &governance,
            )
            .await?;
            tx.commit().await.map_err(internal)?;
            Ok(Json(json!({
                "schema": "hsm.company_os.promotion_experiment.decide.v1",
                "experiment": r.0,
            })))
        }
        // No row matched, so nothing was mutated: roll back rather than commit an
        // empty transaction, and leave no receipt for a mutation that did not happen.
        None => Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "promotion experiment not found" })),
        )),
    }
}

fn internal(e: sqlx::Error) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": e.to_string() })),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn principal_headers(pool: &sqlx::PgPool, company_id: Uuid, name: &str) -> HeaderMap {
        let principal_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'owner','active') RETURNING id",
        )
        .bind(company_id)
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap();
        let token = format!("hsmp_{}_promotion_test", Uuid::new_v4());
        sqlx::query(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,created_by,principal_kind,principal_id)
               VALUES($1,$2,$3,$2,'company_agent',$4)"#,
        )
        .bind(company_id)
        .bind(name)
        .bind(super::super::work_package_governance::hash_principal_token(
            &token,
        ))
        .bind(principal_id)
        .execute(pool)
        .await
        .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().unwrap(),
        );
        headers
    }

    fn admission(
        company_id: Uuid,
        actor: &str,
    ) -> super::super::http_api::VerifiedMutationAdmission {
        super::super::http_api::VerifiedMutationAdmission {
            company_id,
            actor: actor.into(),
            platform_authority: false,
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn registry_promotion_requires_server_evidence_and_a_distinct_verifier(
        pool: sqlx::PgPool,
    ) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('gated-registry-promotion','Gated registry promotion') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let proposer_headers = principal_headers(&pool, company_id, "proposer").await;
        let verifier_headers = principal_headers(&pool, company_id, "verifier").await;
        let snapshot_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_snapshots(company_id,version,hash,state)
               VALUES($1,1,'held-out-1','{}') RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/gated-registry-promotion"),
            Some(pool.clone()),
        );
        let created = create_experiment(
            State(state.clone()),
            Path(company_id),
            proposer_headers.clone(),
            Extension(admission(company_id, "proposer")),
            Json(CreateExperimentBody {
                candidate_slug: "routing-policy".into(),
                candidate_version: "candidate-v2".into(),
                baseline_version: Some("candidate-v1".into()),
                held_out_snapshot_ids: vec![snapshot_id],
                metrics: json!({}),
                decision: json!({}),
                rollback: json!({}),
            }),
        )
        .await
        .expect("candidate experiment created");
        let experiment_id =
            Uuid::parse_str(created["experiment"]["id"].as_str().expect("experiment id")).unwrap();

        let missing = decide_experiment(
            &state,
            &verifier_headers,
            &admission(company_id, "verifier"),
            company_id,
            experiment_id,
            "promoted",
            DecideBody {
                actor: Some("forged-operator".into()),
                reason: Some("missing evidence must fail".into()),
                metrics: json!({}),
                rollback: json!({}),
            },
        )
        .await
        .expect_err("caller-authored JSON cannot promote directly");
        assert_eq!(missing.1 .0["error"], "promotion_eval_run_required");
        let status: String =
            sqlx::query_scalar("SELECT status FROM company_promotion_experiments WHERE id=$1")
                .bind(experiment_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(status, "candidate");

        let eval_run_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_eval_runs
               (company_id,candidate,n_tasks,mean_score,passed)
               VALUES($1,'candidate-v2',1,0.95,TRUE) RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let promoted = decide_experiment(
            &state,
            &verifier_headers,
            &admission(company_id, "verifier"),
            company_id,
            experiment_id,
            "promoted",
            DecideBody {
                actor: Some("forged-operator".into()),
                reason: Some("all server evidence is present".into()),
                metrics: json!({"eval_run_id":eval_run_id}),
                rollback: json!({
                    "target_version":"candidate-v1",
                    "plan":["restore baseline","verify receipts"]
                }),
            },
        )
        .await
        .expect("distinct verifier can promote with complete evidence");
        assert_eq!(promoted["experiment"]["status"], "promoted");
        assert_eq!(
            promoted["experiment"]["decision"]["runtime_authority_created"],
            false
        );
        assert_eq!(promoted["experiment"]["decision"]["actor"], "verifier");
        assert_eq!(
            promoted["experiment"]["decision"]["claimed_actor"],
            "forged-operator"
        );
    }
}
