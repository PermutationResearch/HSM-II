//! Governed links from decisions to execution and settlement evidence.
//!
//! This adapter can only bind canonical facts created by other authorities. It
//! cannot dispatch an action, consume an approval, or assert settlement.

use axum::extract::{Extension, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use company_os_api::decision_episodes::{
    BindDecisionExecutionRequest, BindDecisionSettlementRequest,
};
use company_os_core::decision_episode_store::{
    DecisionEpisodeStoreError, PostgresDecisionEpisodeRepository,
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::decision_episodes_http::{
    ApiError, idempotency_key, no_db, receipt, register_request, store_error,
};

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            company_os_api::http::DECISION_EPISODE_EXECUTIONS_PATH,
            post(bind_execution),
        )
        .route(
            company_os_api::http::DECISION_EPISODE_SETTLEMENTS_PATH,
            post(bind_settlement),
        )
}

fn is_governed_refusal(error: &DecisionEpisodeStoreError) -> bool {
    matches!(
        error,
        DecisionEpisodeStoreError::Domain(_)
            | DecisionEpisodeStoreError::InvalidBindingActor
            | DecisionEpisodeStoreError::NotFound
            | DecisionEpisodeStoreError::ExecutionSourceNotFound
            | DecisionEpisodeStoreError::SettlementEvidenceUnavailable
    )
}

fn refusal_code(error: &DecisionEpisodeStoreError) -> &'static str {
    match error {
        DecisionEpisodeStoreError::Domain(error) => error.code,
        DecisionEpisodeStoreError::InvalidBindingActor => "invalid_decision_binding_actor",
        DecisionEpisodeStoreError::NotFound => "decision_episode_not_found",
        DecisionEpisodeStoreError::ExecutionSourceNotFound => "decision_execution_source_not_found",
        DecisionEpisodeStoreError::SettlementEvidenceUnavailable => {
            "decision_settlement_evidence_unavailable"
        }
        _ => "decision_binding_persistence_failure",
    }
}

async fn bind_execution(
    State(state): State<ConsoleState>,
    Path((company_id, episode_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<BindDecisionExecutionRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let key = idempotency_key(&headers)?.to_owned();
    admission.require_company(company_id)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| super::db_err("decision execution binding", error))?;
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
        &format!("decision_execution_binding:{episode_id}"),
        &key,
        &body,
    )
    .await?
    {
        receipt(
            &mut tx,
            company_id,
            &actor,
            "decision_execution_binding_refused",
            episode_id,
            json!({"code":"duplicate_idempotency_key"}),
            &governance,
        )
        .await?;
        tx.commit()
            .await
            .map_err(|error| super::db_err("decision execution binding refusal", error))?;
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"duplicate_idempotency_key"})),
        ));
    }

    let binding = match PostgresDecisionEpisodeRepository::bind_execution_tx(
        &mut tx,
        company_id,
        episode_id,
        body.source_kind,
        body.source_execution_id,
        &actor,
    )
    .await
    {
        Ok(binding) => binding,
        Err(error) if is_governed_refusal(&error) => {
            receipt(
                &mut tx,
                company_id,
                &actor,
                "decision_execution_binding_refused",
                episode_id,
                json!({
                    "code":refusal_code(&error),
                    "source_kind":body.source_kind,
                    "source_execution_id":body.source_execution_id,
                }),
                &governance,
            )
            .await?;
            tx.commit().await.map_err(|commit_error| {
                super::db_err("decision execution refusal", commit_error)
            })?;
            return Err(store_error(error));
        }
        Err(error) => return Err(store_error(error)),
    };
    receipt(
        &mut tx,
        company_id,
        &actor,
        "decision_execution_bound",
        episode_id,
        json!({
            "binding_id":binding.binding_id,
            "source_kind":binding.source_kind,
            "source_execution_id":binding.source_execution_id,
            "source_status":binding.source_status,
            "source_digest":binding.source_digest,
            "execution_authority_created":false,
        }),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("decision execution binding commit", error))?;
    Ok((StatusCode::CREATED, Json(json!({"binding":binding}))))
}

async fn bind_settlement(
    State(state): State<ConsoleState>,
    Path((company_id, episode_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<BindDecisionSettlementRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let key = idempotency_key(&headers)?.to_owned();
    admission.require_company(company_id)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| super::db_err("decision settlement binding", error))?;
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
        &format!("decision_settlement_binding:{episode_id}"),
        &key,
        &body,
    )
    .await?
    {
        receipt(
            &mut tx,
            company_id,
            &actor,
            "decision_settlement_binding_refused",
            episode_id,
            json!({"code":"duplicate_idempotency_key"}),
            &governance,
        )
        .await?;
        tx.commit()
            .await
            .map_err(|error| super::db_err("decision settlement binding refusal", error))?;
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"duplicate_idempotency_key"})),
        ));
    }

    let binding = match PostgresDecisionEpisodeRepository::bind_settlement_tx(
        &mut tx,
        company_id,
        episode_id,
        body.execution_binding_id,
        &actor,
    )
    .await
    {
        Ok(binding) => binding,
        Err(error) if is_governed_refusal(&error) => {
            receipt(
                &mut tx,
                company_id,
                &actor,
                "decision_settlement_binding_refused",
                episode_id,
                json!({
                    "code":refusal_code(&error),
                    "execution_binding_id":body.execution_binding_id,
                }),
                &governance,
            )
            .await?;
            tx.commit().await.map_err(|commit_error| {
                super::db_err("decision settlement refusal", commit_error)
            })?;
            return Err(store_error(error));
        }
        Err(error) => return Err(store_error(error)),
    };
    receipt(
        &mut tx,
        company_id,
        &actor,
        "decision_settlement_bound",
        episode_id,
        json!({
            "binding_id":binding.binding_id,
            "execution_binding_id":binding.execution_binding_id,
            "disposition":binding.disposition,
            "evidence_digest":binding.evidence_digest,
            "settlement_asserted_by_caller":false,
        }),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("decision settlement binding commit", error))?;
    Ok((StatusCode::CREATED, Json(json!({"binding":binding}))))
}
