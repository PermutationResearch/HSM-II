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
    let decision = json!({
        "actor": body.actor.unwrap_or_else(|| "operator".to_string()),
        "reason": body.reason,
        "decided_at": chrono::Utc::now().to_rfc3339(),
        "status": status,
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
                json!({ "status": status, "claimed_actor": decision.get("actor") }),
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
