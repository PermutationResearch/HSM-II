//! Outcome-evidence and Decision Story adapters for first-class decisions.

mod memory_retrieval;

use axum::extract::{Extension, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use company_os_api::decision_episodes::{
    DecisionStoryV1, MaterializeOutcomeRequestsRequest, ObserveDecisionOutcomeRequest,
    OutcomeEvidenceRequestV1,
};
use company_os_core::decision_episode::DecisionCommand;
use company_os_core::decision_episode_store::{
    DecisionEpisodeStoreError, PostgresDecisionEpisodeRepository,
};
use company_os_core::decision_learning_consumer::PostgresDecisionLearningConsumer;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::decision_episodes_http::{
    idempotency_key, learning_error, no_db, receipt, register_request, store_error, ApiError,
};

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            company_os_api::http::DECISION_OUTCOME_REQUESTS_PATH,
            get(list_outcome_requests).post(materialize_outcome_requests),
        )
        .route(
            company_os_api::http::DECISION_EPISODE_OUTCOMES_PATH,
            post(observe_outcome),
        )
        .route(
            company_os_api::http::DECISION_EPISODE_STORY_PATH,
            get(get_decision_story),
        )
}

async fn materialize_outcome_requests(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<MaterializeOutcomeRequestsRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let key = idempotency_key(&headers)?.to_owned();
    let limit = body.limit.unwrap_or(100);
    if limit == 0 || limit > 500 {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"invalid_outcome_request_limit"})),
        ));
    }
    admission.require_company(company_id)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| super::db_err("decision outcome request admission", error))?;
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
    if !register_request(
        &mut tx,
        company_id,
        "decision_outcome_request_materialization",
        &key,
        &body,
    )
    .await?
    {
        receipt(
            &mut tx,
            company_id,
            &actor,
            "decision_outcome_request_materialization_refused",
            company_id,
            json!({"code":"duplicate_idempotency_key"}),
            &governance,
        )
        .await?;
        tx.commit()
            .await
            .map_err(|error| super::db_err("decision outcome request refusal", error))?;
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"duplicate_idempotency_key"})),
        ));
    }
    let as_of = chrono::Utc::now();
    let created = PostgresDecisionEpisodeRepository::materialize_due_outcome_requests_tx(
        &mut tx, company_id, as_of, &actor, limit,
    )
    .await
    .map_err(store_error)?;
    receipt(
        &mut tx,
        company_id,
        &actor,
        "decision_outcome_requests_materialized",
        company_id,
        json!({
            "as_of": as_of,
            "created_count": created.len(),
            "episode_ids": created.iter().map(|request| request.episode_id).collect::<Vec<_>>()
        }),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("decision outcome request commit", error))?;
    let requests: Vec<_> = created
        .into_iter()
        .map(OutcomeEvidenceRequestV1::from)
        .collect();
    Ok((StatusCode::OK, Json(json!({"requests":requests}))))
}

async fn list_outcome_requests(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| super::db_err("decision outcome request read", error))?;
    super::http_ops::require_company_decision_read_principal_tx(&mut tx, company_id, &headers)
        .await?;
    let requests =
        PostgresDecisionEpisodeRepository::list_outcome_requests_tx(&mut tx, company_id, 100)
            .await
            .map_err(store_error)?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("decision outcome request read commit", error))?;
    let requests: Vec<_> = requests
        .into_iter()
        .map(OutcomeEvidenceRequestV1::from)
        .collect();
    Ok(Json(json!({"requests":requests})))
}

async fn observe_outcome(
    State(state): State<ConsoleState>,
    Path((company_id, episode_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ObserveDecisionOutcomeRequest>,
) -> Result<Json<Value>, ApiError> {
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let key = idempotency_key(&headers)?.to_owned();
    admission.require_company(company_id)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| super::db_err("decision outcome admission", error))?;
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
    let command = DecisionCommand::ObserveOutcome(body.observation.clone());
    if !company_os_api::decision_episodes::outcome_observation_is_not_future(
        &body.observation,
        chrono::Utc::now(),
    ) {
        receipt(
            &mut tx,
            company_id,
            &actor,
            "decision_episode_command_refused",
            episode_id,
            json!({"code":"outcome_time_in_future","event_kind":"outcome_observed"}),
            &governance,
        )
        .await?;
        tx.commit()
            .await
            .map_err(|error| super::db_err("decision outcome refusal", error))?;
        return Err((
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"error":"outcome_time_in_future"})),
        ));
    }
    if !register_request(
        &mut tx,
        company_id,
        &format!("decision_episode_outcome:{episode_id}"),
        &key,
        &body,
    )
    .await?
    {
        receipt(
            &mut tx,
            company_id,
            &actor,
            "decision_episode_command_refused",
            episode_id,
            json!({"code":"duplicate_idempotency_key","event_kind":"outcome_observed"}),
            &governance,
        )
        .await?;
        tx.commit()
            .await
            .map_err(|error| super::db_err("decision outcome refusal", error))?;
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"duplicate_idempotency_key"})),
        ));
    }
    let verified_use = if let Some(use_ref) = &body.memory_retrieval_use {
        match memory_retrieval::verify_use_tx(
            &mut tx,
            company_id,
            episode_id,
            &actor,
            &governance,
            &body.observation,
            use_ref,
        )
        .await
        {
            Ok(verified) => Some(verified),
            Err(error) if error.0.is_client_error() => {
                receipt(
                    &mut tx,
                    company_id,
                    &actor,
                    "decision_episode_command_refused",
                    episode_id,
                    json!({"code":error.1.0["error"],"event_kind":"outcome_observed"}),
                    &governance,
                )
                .await?;
                tx.commit()
                    .await
                    .map_err(|error| super::db_err("memory retrieval use refusal", error))?;
                return Err(error);
            }
            Err(error) => return Err(error),
        }
    } else {
        None
    };
    let appended = if let Some(verified) = &verified_use {
        PostgresDecisionEpisodeRepository::append_if_head_tx(
            &mut tx,
            company_id,
            episode_id,
            command,
            &verified.head,
        )
        .await
    } else {
        PostgresDecisionEpisodeRepository::append_tx(&mut tx, company_id, episode_id, command).await
    };
    let stored = match appended {
        Ok(stored) => stored,
        Err(DecisionEpisodeStoreError::Domain(error)) => {
            receipt(
                &mut tx,
                company_id,
                &actor,
                "decision_episode_command_refused",
                episode_id,
                json!({"code":error.code,"field":error.field,"event_kind":"outcome_observed"}),
                &governance,
            )
            .await?;
            tx.commit()
                .await
                .map_err(|commit_error| super::db_err("decision outcome refusal", commit_error))?;
            return Err((
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(json!({"error":error.code,"field":error.field})),
            ));
        }
        Err(error) => return Err(store_error(error)),
    };
    receipt(
        &mut tx,
        company_id,
        &actor,
        "decision_episode_event_appended",
        episode_id,
        json!({
            "event_kind":"outcome_observed",
            "sequence":stored.head.sequence,
            "event_hash":stored.head.event_hash
        }),
        &governance,
    )
    .await?;
    if let Some(verified) = verified_use {
        receipt(
            &mut tx,
            company_id,
            &actor,
            "memory_retrieval_use_verified",
            episode_id,
            verified.evidence,
            &governance,
        )
        .await?;
    }
    tx.commit()
        .await
        .map_err(|error| super::db_err("decision outcome commit", error))?;
    Ok(Json(json!({"episode":stored})))
}

async fn get_decision_story(
    State(state): State<ConsoleState>,
    Path((company_id, episode_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| super::db_err("decision story read", error))?;
    super::http_ops::require_company_decision_read_principal_tx(&mut tx, company_id, &headers)
        .await?;
    let stored = PostgresDecisionEpisodeRepository::load_tx(&mut tx, company_id, episode_id)
        .await
        .map_err(store_error)?;
    let request =
        PostgresDecisionEpisodeRepository::load_outcome_request_tx(&mut tx, company_id, episode_id)
            .await
            .map_err(store_error)?
            .map(OutcomeEvidenceRequestV1::from);
    let (executions, settlements) =
        PostgresDecisionEpisodeRepository::load_action_bindings_tx(&mut tx, company_id, episode_id)
            .await
            .map_err(store_error)?;
    let learning_influences =
        PostgresDecisionLearningConsumer::load_for_decision_tx(&mut tx, company_id, episode_id)
            .await
            .map_err(learning_error)?;
    let story = DecisionStoryV1::try_from_evidence(
        stored.decision_key,
        stored.document,
        request,
        executions,
        settlements,
    )
    .map_err(|error| store_error(DecisionEpisodeStoreError::Domain(error)))?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("decision story read commit", error))?;
    Ok(Json(
        json!({"story":story,"learning_influences":learning_influences}),
    ))
}
