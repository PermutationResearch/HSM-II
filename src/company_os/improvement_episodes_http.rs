//! Authenticated HTTP adapter for Improvement Episode attribution.
//!
//! These routes bind facts produced by existing decision, evaluation,
//! promotion, and observed-successor authorities. They do not run or promote
//! an improvement candidate.

use axum::extract::{Extension, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use company_os_api::improvement_episodes::{
    BindImprovementEvaluationRequest, BindImprovementPromotionRequest,
    BindImprovementSuccessorRequest, CreateImprovementEpisodeRequest, ImprovementStoryV1,
};
use company_os_core::improvement_episode::ImprovementEpisodeRoot;
use company_os_core::improvement_episode_store::{
    ImprovementEpisodeStoreError, PostgresImprovementEpisodeRepository,
};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

type ApiError = (StatusCode, Json<Value>);

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            company_os_api::http::IMPROVEMENT_EPISODES_PATH,
            get(list_episodes).post(create_episode),
        )
        .route(
            company_os_api::http::IMPROVEMENT_EPISODE_PATH,
            get(get_episode),
        )
        .route(
            company_os_api::http::IMPROVEMENT_EPISODE_EVALUATIONS_PATH,
            post(bind_evaluation),
        )
        .route(
            company_os_api::http::IMPROVEMENT_EPISODE_PROMOTIONS_PATH,
            post(bind_promotion),
        )
        .route(
            company_os_api::http::IMPROVEMENT_EPISODE_SUCCESSORS_PATH,
            post(bind_successor),
        )
}

fn store_error(error: ImprovementEpisodeStoreError) -> ApiError {
    match error {
        ImprovementEpisodeStoreError::Domain(error) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"error":error.code,"field":error.field})),
        ),
        ImprovementEpisodeStoreError::InvalidImprovementKey => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"invalid_improvement_key"})),
        ),
        ImprovementEpisodeStoreError::IdempotencyConflict => (
            StatusCode::CONFLICT,
            Json(json!({"error":"improvement_episode_idempotency_conflict"})),
        ),
        ImprovementEpisodeStoreError::NotFound => (
            StatusCode::NOT_FOUND,
            Json(json!({"error":"improvement_episode_not_found"})),
        ),
        ImprovementEpisodeStoreError::CanonicalEvidenceUnavailable => (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"error":"canonical_improvement_evidence_unavailable"})),
        ),
        ImprovementEpisodeStoreError::Persistence(error) => {
            super::db_err("improvement episode", error)
        }
    }
}

async fn receipt(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    action: &str,
    episode_id: Uuid,
    payload: Value,
    governance: &Value,
) -> Result<(), ApiError> {
    super::tool_catalog::record_governed_receipt_tx(
        tx,
        company_id,
        actor,
        action,
        "improvement_episode",
        &episode_id.to_string(),
        payload,
        governance,
    )
    .await
}

async fn register<T: Serialize>(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    scope: &str,
    key: &str,
    body: &T,
) -> Result<bool, ApiError> {
    super::decision_episodes_http::register_request(tx, company_id, scope, key, body).await
}

async fn create_episode(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<CreateImprovementEpisodeRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let pool = state.company_db.as_ref().ok_or_else(super::no_db)?;
    let key = super::decision_episodes_http::idempotency_key(&headers)?.to_owned();
    admission.require_company(company_id)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| super::db_err("improvement admission", error))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    if !register(
        &mut tx,
        company_id,
        "improvement_episode_create",
        &key,
        &body,
    )
    .await?
    {
        receipt(
            &mut tx,
            company_id,
            &actor,
            "improvement_episode_create_refused",
            body.episode_id,
            json!({"code":"duplicate_idempotency_key"}),
            &governance,
        )
        .await?;
        tx.commit()
            .await
            .map_err(|error| super::db_err("improvement refusal", error))?;
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"duplicate_idempotency_key"})),
        ));
    }
    let root = ImprovementEpisodeRoot {
        episode_id: body.episode_id,
        company_id,
        source_decision_episode_id: body.source_decision_episode_id,
        source_outcome_observation_id: body.source_outcome_observation_id,
        learning_proposal_id: body.learning_proposal_id,
        evaluator: body.evaluator,
        budget: body.budget,
        opened_by: actor.clone(),
        opened_at: chrono::Utc::now(),
    };
    let mut evidence_tx = sqlx::Acquire::begin(&mut *tx)
        .await
        .map_err(|error| super::db_err("improvement source savepoint", error))?;
    let stored_result = PostgresImprovementEpisodeRepository::create_tx(
        &mut evidence_tx,
        &body.improvement_key,
        root,
    )
    .await;
    let stored = match stored_result {
        Ok(stored) => {
            evidence_tx
                .commit()
                .await
                .map_err(|error| super::db_err("improvement source savepoint", error))?;
            stored
        }
        Err(error) => {
            evidence_tx.rollback().await.map_err(|rollback_error| {
                super::db_err("improvement source savepoint rollback", rollback_error)
            })?;
            match error {
                error @ ImprovementEpisodeStoreError::Domain(_)
                | error @ ImprovementEpisodeStoreError::CanonicalEvidenceUnavailable => {
                    receipt(
                        &mut tx,
                        company_id,
                        &actor,
                        "improvement_episode_create_refused",
                        body.episode_id,
                        json!({"code":"invalid_or_unavailable_improvement_source"}),
                        &governance,
                    )
                    .await?;
                    tx.commit().await.map_err(|commit_error| {
                        super::db_err("improvement refusal", commit_error)
                    })?;
                    return Err(store_error(error));
                }
                error => return Err(store_error(error)),
            }
        }
    };
    receipt(
        &mut tx,
        company_id,
        &actor,
        "improvement_episode_created",
        body.episode_id,
        json!({
            "decision_episode_id":body.source_decision_episode_id,
            "outcome_observation_id":body.source_outcome_observation_id,
            "learning_proposal_id":body.learning_proposal_id,
            "promotion_authority_created":false,
        }),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("improvement create commit", error))?;
    let story = ImprovementStoryV1::try_from_stored(stored).map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":error.code,"field":error.field})),
        )
    })?;
    Ok((StatusCode::CREATED, Json(json!({"story":story}))))
}

async fn bind_evaluation(
    State(state): State<ConsoleState>,
    Path((company_id, episode_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<BindImprovementEvaluationRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let pool = state.company_db.as_ref().ok_or_else(super::no_db)?;
    let key = super::decision_episodes_http::idempotency_key(&headers)?.to_owned();
    admission.require_company(company_id)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| super::db_err("improvement evaluation", error))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    if !register(
        &mut tx,
        company_id,
        &format!("improvement_evaluation:{episode_id}"),
        &key,
        &body,
    )
    .await?
    {
        return duplicate_refusal(
            tx,
            company_id,
            episode_id,
            &actor,
            "improvement_evaluation_binding_refused",
            &governance,
        )
        .await;
    }
    let mut evidence_tx = sqlx::Acquire::begin(&mut *tx)
        .await
        .map_err(|error| super::db_err("improvement evaluation savepoint", error))?;
    let binding_result = PostgresImprovementEpisodeRepository::bind_evaluation_tx(
        &mut evidence_tx,
        company_id,
        episode_id,
        body.source_eval_run_id,
        &actor,
    )
    .await;
    let binding = match binding_result {
        Ok(binding) => {
            evidence_tx
                .commit()
                .await
                .map_err(|error| super::db_err("improvement evaluation savepoint", error))?;
            binding
        }
        Err(error) => {
            evidence_tx.rollback().await.map_err(|rollback_error| {
                super::db_err("improvement evaluation savepoint rollback", rollback_error)
            })?;
            match error {
                error @ ImprovementEpisodeStoreError::CanonicalEvidenceUnavailable
                | error @ ImprovementEpisodeStoreError::NotFound => {
                    receipt(&mut tx, company_id, &actor, "improvement_evaluation_binding_refused", episode_id, json!({"code":"canonical_evaluation_unavailable","source_eval_run_id":body.source_eval_run_id}), &governance).await?;
                    tx.commit().await.map_err(|commit_error| {
                        super::db_err("improvement evaluation refusal", commit_error)
                    })?;
                    return Err(store_error(error));
                }
                error => return Err(store_error(error)),
            }
        }
    };
    receipt(&mut tx, company_id, &actor, "improvement_evaluation_bound", episode_id, json!({"binding_id":binding.binding_id,"source_eval_run_id":binding.source_eval_run_id,"source_digest":binding.source_digest,"promotion_authority_created":false}), &governance).await?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("improvement evaluation commit", error))?;
    Ok((StatusCode::CREATED, Json(json!({"binding":binding}))))
}

async fn bind_promotion(
    State(state): State<ConsoleState>,
    Path((company_id, episode_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<BindImprovementPromotionRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let pool = state.company_db.as_ref().ok_or_else(super::no_db)?;
    let key = super::decision_episodes_http::idempotency_key(&headers)?.to_owned();
    admission.require_company(company_id)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| super::db_err("improvement promotion", error))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    if !register(
        &mut tx,
        company_id,
        &format!("improvement_promotion:{episode_id}"),
        &key,
        &body,
    )
    .await?
    {
        return duplicate_refusal(
            tx,
            company_id,
            episode_id,
            &actor,
            "improvement_promotion_binding_refused",
            &governance,
        )
        .await;
    }
    let mut evidence_tx = sqlx::Acquire::begin(&mut *tx)
        .await
        .map_err(|error| super::db_err("improvement promotion savepoint", error))?;
    let binding_result = PostgresImprovementEpisodeRepository::bind_promotion_tx(
        &mut evidence_tx,
        company_id,
        episode_id,
        body.source_promotion_id,
        &actor,
    )
    .await;
    let binding = match binding_result {
        Ok(binding) => {
            evidence_tx
                .commit()
                .await
                .map_err(|error| super::db_err("improvement promotion savepoint", error))?;
            binding
        }
        Err(error) => {
            evidence_tx.rollback().await.map_err(|rollback_error| {
                super::db_err("improvement promotion savepoint rollback", rollback_error)
            })?;
            match error {
                error @ ImprovementEpisodeStoreError::CanonicalEvidenceUnavailable
                | error @ ImprovementEpisodeStoreError::NotFound => {
                    receipt(&mut tx, company_id, &actor, "improvement_promotion_binding_refused", episode_id, json!({"code":"canonical_promotion_unavailable","source_promotion_id":body.source_promotion_id}), &governance).await?;
                    tx.commit().await.map_err(|commit_error| {
                        super::db_err("improvement promotion refusal", commit_error)
                    })?;
                    return Err(store_error(error));
                }
                error => return Err(store_error(error)),
            }
        }
    };
    receipt(&mut tx, company_id, &actor, "improvement_promotion_bound", episode_id, json!({"binding_id":binding.binding_id,"source_promotion_id":binding.source_promotion_id,"promoted_skill_id":binding.promoted_skill_id,"source_digest":binding.source_digest,"promotion_performed_by_route":false}), &governance).await?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("improvement promotion commit", error))?;
    Ok((StatusCode::CREATED, Json(json!({"binding":binding}))))
}

async fn bind_successor(
    State(state): State<ConsoleState>,
    Path((company_id, episode_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<BindImprovementSuccessorRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let pool = state.company_db.as_ref().ok_or_else(super::no_db)?;
    let key = super::decision_episodes_http::idempotency_key(&headers)?.to_owned();
    admission.require_company(company_id)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| super::db_err("improvement successor", error))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    if !register(
        &mut tx,
        company_id,
        &format!("improvement_successor:{episode_id}"),
        &key,
        &body,
    )
    .await?
    {
        return duplicate_refusal(
            tx,
            company_id,
            episode_id,
            &actor,
            "improvement_successor_binding_refused",
            &governance,
        )
        .await;
    }
    let mut evidence_tx = sqlx::Acquire::begin(&mut *tx)
        .await
        .map_err(|error| super::db_err("improvement successor savepoint", error))?;
    let binding_result = PostgresImprovementEpisodeRepository::bind_successor_tx(
        &mut evidence_tx,
        company_id,
        episode_id,
        body.source_cycle_id,
        &actor,
    )
    .await;
    let binding = match binding_result {
        Ok(binding) => {
            evidence_tx
                .commit()
                .await
                .map_err(|error| super::db_err("improvement successor savepoint", error))?;
            binding
        }
        Err(error) => {
            evidence_tx.rollback().await.map_err(|rollback_error| {
                super::db_err("improvement successor savepoint rollback", rollback_error)
            })?;
            match error {
                error @ ImprovementEpisodeStoreError::CanonicalEvidenceUnavailable
                | error @ ImprovementEpisodeStoreError::NotFound => {
                    receipt(&mut tx, company_id, &actor, "improvement_successor_binding_refused", episode_id, json!({"code":"canonical_successor_unavailable","source_cycle_id":body.source_cycle_id}), &governance).await?;
                    tx.commit().await.map_err(|commit_error| {
                        super::db_err("improvement successor refusal", commit_error)
                    })?;
                    return Err(store_error(error));
                }
                error => return Err(store_error(error)),
            }
        }
    };
    receipt(&mut tx, company_id, &actor, "improvement_successor_bound", episode_id, json!({"binding_id":binding.binding_id,"source_cycle_id":binding.source_cycle_id,"exposure_run_id":binding.exposure_run_id,"outcome_apply_id":binding.outcome_apply_id,"source_digest":binding.source_digest,"learning_claim":"observed_successor_only"}), &governance).await?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("improvement successor commit", error))?;
    Ok((StatusCode::CREATED, Json(json!({"binding":binding}))))
}

async fn duplicate_refusal(
    mut tx: Transaction<'_, Postgres>,
    company_id: Uuid,
    episode_id: Uuid,
    actor: &str,
    action: &str,
    governance: &Value,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    receipt(
        &mut tx,
        company_id,
        actor,
        action,
        episode_id,
        json!({"code":"duplicate_idempotency_key"}),
        governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("improvement duplicate refusal", error))?;
    Err((
        StatusCode::CONFLICT,
        Json(json!({"error":"duplicate_idempotency_key"})),
    ))
}

async fn get_episode(
    State(state): State<ConsoleState>,
    Path((company_id, episode_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let pool = state.company_db.as_ref().ok_or_else(super::no_db)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| super::db_err("improvement read", error))?;
    super::http_ops::require_company_read_principal_tx(&mut tx, company_id, &headers).await?;
    let stored = PostgresImprovementEpisodeRepository::load_tx(&mut tx, company_id, episode_id)
        .await
        .map_err(store_error)?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("improvement read commit", error))?;
    let story = ImprovementStoryV1::try_from_stored(stored).map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":error.code,"field":error.field})),
        )
    })?;
    Ok(Json(json!({"story":story})))
}

async fn list_episodes(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let pool = state.company_db.as_ref().ok_or_else(super::no_db)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| super::db_err("improvement list", error))?;
    super::http_ops::require_company_read_principal_tx(&mut tx, company_id, &headers).await?;
    let episodes = PostgresImprovementEpisodeRepository::list_tx(&mut tx, company_id)
        .await
        .map_err(store_error)?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("improvement list commit", error))?;
    Ok(Json(json!({"episodes":episodes})))
}
