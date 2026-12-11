//! Authenticated HTTP adapter for first-class decision episodes.

mod codex;
mod codex_memory;
mod codex_recommendation;

use axum::extract::{Extension, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use company_os_api::decision_episodes::{
    CreateDecisionEpisodeRequest, DecisionEpisodeCommandRequest,
};
use company_os_core::decision_episode::{DecisionCommand, DecisionMode};
use company_os_core::decision_episode_store::{
    DecisionEpisodeStoreError, PostgresDecisionEpisodeRepository,
};
use company_os_core::decision_learning_consumer::{
    DecisionLearningConsumerError, PostgresDecisionLearningConsumer,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            company_os_api::http::DECISION_EPISODES_PATH,
            get(list_episodes).post(create_episode),
        )
        .route(
            company_os_api::http::DECISION_EPISODE_PATH,
            get(get_episode),
        )
        .route(
            company_os_api::http::DECISION_EPISODE_COMMANDS_PATH,
            post(append_command),
        )
        .route(
            company_os_api::http::DECISION_EPISODE_CODEX_RECOMMENDATION_PATH,
            post(codex_recommendation::recommend_with_codex),
        )
        .route(
            company_os_api::http::QUALIFIED_DECISION_LEARNINGS_PATH,
            get(list_qualified_learnings),
        )
}

pub(super) fn learning_error(error: DecisionLearningConsumerError) -> ApiError {
    match error {
        DecisionLearningConsumerError::InvalidActor => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"invalid_decision_learning_actor"})),
        ),
        DecisionLearningConsumerError::UnqualifiedLearning => (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"error":"unqualified_decision_learning"})),
        ),
        DecisionLearningConsumerError::Persistence(error) => {
            super::db_err("decision learning consumer", error)
        }
    }
}

pub(super) type ApiError = (StatusCode, Json<Value>);

pub(super) fn no_db() -> ApiError {
    super::no_db()
}

pub(super) fn store_error(error: DecisionEpisodeStoreError) -> ApiError {
    match error {
        DecisionEpisodeStoreError::Domain(error) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"error":error.code,"field":error.field})),
        ),
        DecisionEpisodeStoreError::InvalidDecisionKey => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"invalid_decision_key"})),
        ),
        DecisionEpisodeStoreError::InvalidOutcomeRequest => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"invalid_outcome_request"})),
        ),
        DecisionEpisodeStoreError::InvalidBindingActor => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"invalid_decision_binding_actor"})),
        ),
        DecisionEpisodeStoreError::IdempotencyConflict => (
            StatusCode::CONFLICT,
            Json(json!({"error":"decision_idempotency_conflict"})),
        ),
        DecisionEpisodeStoreError::HeadConflict => (
            StatusCode::CONFLICT,
            Json(json!({"error":"decision_episode_head_changed"})),
        ),
        DecisionEpisodeStoreError::NotFound => (
            StatusCode::NOT_FOUND,
            Json(json!({"error":"decision_episode_not_found"})),
        ),
        DecisionEpisodeStoreError::ExecutionSourceNotFound => (
            StatusCode::NOT_FOUND,
            Json(json!({"error":"decision_execution_source_not_found"})),
        ),
        DecisionEpisodeStoreError::SettlementEvidenceUnavailable => (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"error":"decision_settlement_evidence_unavailable"})),
        ),
        DecisionEpisodeStoreError::Integrity { code, sequence } => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(
                json!({"error":"decision_episode_integrity_failure","code":code,"sequence":sequence}),
            ),
        ),
        DecisionEpisodeStoreError::Serialization(message) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":"decision_episode_serialization_failed","message":message})),
        ),
        DecisionEpisodeStoreError::Persistence(error) => super::db_err("decision episode", error),
        DecisionEpisodeStoreError::LockPoisoned => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":"decision_episode_store_lock_poisoned"})),
        ),
    }
}

pub(super) fn idempotency_key(headers: &HeaderMap) -> Result<&str, ApiError> {
    let key = headers
        .get("Idempotency-Key")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"idempotency_key_required"})),
            )
        })?;
    if key.len() > 256 || key.bytes().any(|byte| byte.is_ascii_control()) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"invalid_idempotency_key"})),
        ));
    }
    Ok(key)
}

pub(super) async fn register_request<T: Serialize>(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    scope: &str,
    key: &str,
    body: &T,
) -> Result<bool, ApiError> {
    let payload = serde_json::to_value(body).map_err(|error| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"invalid_decision_request","message":error.to_string()})),
        )
    })?;
    super::http_ops::register_idempotency_tx(tx, company_id, scope, key, &payload)
        .await
        .map_err(|error| super::db_err("decision episode idempotency", error))
}

pub(super) async fn receipt(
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
        "decision_episode",
        &episode_id.to_string(),
        payload,
        governance,
    )
    .await
}

async fn create_episode(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<CreateDecisionEpisodeRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let key = idempotency_key(&headers)?.to_owned();
    let episode_id = body.open.episode_id;
    admission.require_company(company_id)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| super::db_err("decision episode admission", error))?;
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
    if body.open.company_id != company_id || body.open.opened_by != actor {
        receipt(
            &mut tx,
            company_id,
            &actor,
            "decision_episode_create_refused",
            episode_id,
            json!({"code":"decision_open_identity_mismatch"}),
            &governance,
        )
        .await?;
        tx.commit()
            .await
            .map_err(|error| super::db_err("decision refusal", error))?;
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error":"decision_open_identity_mismatch"})),
        ));
    }
    if !register_request(&mut tx, company_id, "decision_episode_create", &key, &body).await? {
        receipt(
            &mut tx,
            company_id,
            &actor,
            "decision_episode_create_refused",
            episode_id,
            json!({"code":"duplicate_idempotency_key"}),
            &governance,
        )
        .await?;
        tx.commit()
            .await
            .map_err(|error| super::db_err("decision refusal", error))?;
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"duplicate_idempotency_key"})),
        ));
    }
    let stored =
        match PostgresDecisionEpisodeRepository::create_tx(&mut tx, &body.decision_key, body.open)
            .await
        {
            Ok(stored) => stored,
            Err(DecisionEpisodeStoreError::Domain(error)) => {
                receipt(
                    &mut tx,
                    company_id,
                    &actor,
                    "decision_episode_create_refused",
                    episode_id,
                    json!({"code":error.code,"field":error.field}),
                    &governance,
                )
                .await?;
                tx.commit()
                    .await
                    .map_err(|commit_error| super::db_err("decision refusal", commit_error))?;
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
        "decision_episode_created",
        episode_id,
        json!({"decision_key":stored.decision_key,"sequence":stored.head.sequence}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("decision create commit", error))?;
    Ok((StatusCode::CREATED, Json(json!({"episode":stored}))))
}

fn command_event_kind(command: &DecisionCommand) -> &'static str {
    match command {
        DecisionCommand::RecordRecommendation(_) => "recommendation_recorded",
        DecisionCommand::RecordHumanIntervention(_) => "human_intervention_recorded",
        DecisionCommand::Resolve(_) => "decision_resolved",
        DecisionCommand::ObserveOutcome(_) => "outcome_observed",
        DecisionCommand::ProposeLearning(_) => "learning_proposed",
    }
}

fn command_actor_matches(command: &DecisionCommand, actor: &str) -> bool {
    match command {
        DecisionCommand::RecordHumanIntervention(intervention) => intervention.actor_ref == actor,
        DecisionCommand::Resolve(resolution)
            if matches!(resolution.mode, DecisionMode::Human | DecisionMode::Hybrid) =>
        {
            resolution.decided_by == actor
        }
        _ => true,
    }
}

fn command_requires_human(command: &DecisionCommand) -> bool {
    match command {
        DecisionCommand::RecordHumanIntervention(_) => true,
        DecisionCommand::Resolve(resolution) => {
            matches!(resolution.mode, DecisionMode::Human | DecisionMode::Hybrid)
        }
        _ => false,
    }
}

async fn append_command(
    State(state): State<ConsoleState>,
    Path((company_id, episode_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<DecisionEpisodeCommandRequest>,
) -> Result<Json<Value>, ApiError> {
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let key = idempotency_key(&headers)?.to_owned();
    let kind = command_event_kind(&body.command);
    admission.require_company(company_id)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| super::db_err("decision command admission", error))?;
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
    if matches!(
        &body.command,
        DecisionCommand::RecordRecommendation(recommendation) if recommendation.model_provenance.is_some()
    ) {
        receipt(
            &mut tx,
            company_id,
            &actor,
            "decision_episode_command_refused",
            episode_id,
            json!({"code":"server_model_provenance_required","event_kind":kind}),
            &governance,
        )
        .await?;
        tx.commit()
            .await
            .map_err(|error| super::db_err("decision provenance refusal", error))?;
        return Err((
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"error":"server_model_provenance_required"})),
        ));
    }
    if !command_actor_matches(&body.command, &actor) {
        receipt(
            &mut tx,
            company_id,
            &actor,
            "decision_episode_command_refused",
            episode_id,
            json!({"code":"decision_actor_mismatch","event_kind":kind}),
            &governance,
        )
        .await?;
        tx.commit()
            .await
            .map_err(|error| super::db_err("decision refusal", error))?;
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error":"decision_actor_mismatch"})),
        ));
    }
    let human_authority = if command_requires_human(&body.command) {
        let authority = super::tool_call_approvals::active_human_decider_authority_tx(
            &mut tx,
            company_id,
            &actor,
            &governance,
        )
        .await
        .map_err(|error| super::db_err("decision human authority", error))?;
        let Some(authority) = authority else {
            let (status, body) = super::tool_call_approvals::human_membership_required();
            let reason = json!({"code":body.0["code"],"event_kind":kind});
            receipt(
                &mut tx,
                company_id,
                &actor,
                "decision_episode_command_refused",
                episode_id,
                reason,
                &governance,
            )
            .await?;
            tx.commit()
                .await
                .map_err(|error| super::db_err("decision refusal", error))?;
            return Err((status, body));
        };
        Some(json!({"membership_id":authority.membership_id,"role":authority.role}))
    } else {
        None
    };
    if matches!(
        &body.command,
        DecisionCommand::ObserveOutcome(outcome)
            if !company_os_api::decision_episodes::outcome_observation_is_not_future(
                outcome,
                chrono::Utc::now(),
            )
    ) {
        receipt(
            &mut tx,
            company_id,
            &actor,
            "decision_episode_command_refused",
            episode_id,
            json!({"code":"outcome_time_in_future","event_kind":kind}),
            &governance,
        )
        .await?;
        tx.commit()
            .await
            .map_err(|error| super::db_err("decision refusal", error))?;
        return Err((
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"error":"outcome_time_in_future"})),
        ));
    }
    if !register_request(
        &mut tx,
        company_id,
        &format!("decision_episode_command:{episode_id}"),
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
            json!({"code":"duplicate_idempotency_key","event_kind":kind}),
            &governance,
        )
        .await?;
        tx.commit()
            .await
            .map_err(|error| super::db_err("decision refusal", error))?;
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"duplicate_idempotency_key"})),
        ));
    }
    if !body.learning_influence_episode_ids.is_empty()
        && !matches!(&body.command, DecisionCommand::RecordRecommendation(_))
    {
        receipt(
            &mut tx,
            company_id,
            &actor,
            "decision_learning_influence_refused",
            episode_id,
            json!({
                "code":"learning_influence_requires_recommendation",
                "event_kind":kind,
                "improvement_episode_ids":body.learning_influence_episode_ids,
            }),
            &governance,
        )
        .await?;
        tx.commit()
            .await
            .map_err(|error| super::db_err("decision learning refusal", error))?;
        return Err((
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"error":"learning_influence_requires_recommendation"})),
        ));
    }
    let mut unique_influences = body.learning_influence_episode_ids.clone();
    unique_influences.sort_unstable();
    unique_influences.dedup();
    if unique_influences.len() != body.learning_influence_episode_ids.len() {
        receipt(
            &mut tx,
            company_id,
            &actor,
            "decision_learning_influence_refused",
            episode_id,
            json!({
                "code":"duplicate_learning_influence_episode_id",
                "event_kind":kind,
                "improvement_episode_ids":body.learning_influence_episode_ids,
            }),
            &governance,
        )
        .await?;
        tx.commit()
            .await
            .map_err(|error| super::db_err("decision learning refusal", error))?;
        return Err((
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"error":"duplicate_learning_influence_episode_id"})),
        ));
    }
    let mut recommendation_tx = sqlx::Acquire::begin(&mut *tx)
        .await
        .map_err(|error| super::db_err("decision recommendation savepoint", error))?;
    let stored = match PostgresDecisionEpisodeRepository::append_tx(
        &mut recommendation_tx,
        company_id,
        episode_id,
        body.command,
    )
    .await
    {
        Ok(stored) => stored,
        Err(DecisionEpisodeStoreError::Domain(error)) => {
            recommendation_tx
                .rollback()
                .await
                .map_err(|rollback_error| {
                    super::db_err("decision recommendation savepoint rollback", rollback_error)
                })?;
            receipt(
                &mut tx,
                company_id,
                &actor,
                "decision_episode_command_refused",
                episode_id,
                json!({"code":error.code,"field":error.field,"event_kind":kind}),
                &governance,
            )
            .await?;
            tx.commit()
                .await
                .map_err(|commit_error| super::db_err("decision refusal", commit_error))?;
            return Err((
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(json!({"error":error.code,"field":error.field})),
            ));
        }
        Err(error) => {
            recommendation_tx
                .rollback()
                .await
                .map_err(|rollback_error| {
                    super::db_err("decision recommendation savepoint rollback", rollback_error)
                })?;
            return Err(store_error(error));
        }
    };
    let mut influences = Vec::with_capacity(body.learning_influence_episode_ids.len());
    for improvement_episode_id in &body.learning_influence_episode_ids {
        match PostgresDecisionLearningConsumer::bind_to_recommendation_tx(
            &mut recommendation_tx,
            company_id,
            episode_id,
            stored.head.sequence,
            *improvement_episode_id,
            &actor,
        )
        .await
        {
            Ok(influence) => influences.push(influence),
            Err(DecisionLearningConsumerError::UnqualifiedLearning) => {
                recommendation_tx
                    .rollback()
                    .await
                    .map_err(|rollback_error| {
                        super::db_err("decision recommendation savepoint rollback", rollback_error)
                    })?;
                receipt(
                    &mut tx,
                    company_id,
                    &actor,
                    "decision_learning_influence_refused",
                    episode_id,
                    json!({
                        "code":"unqualified_decision_learning",
                        "event_kind":kind,
                        "improvement_episode_ids":body.learning_influence_episode_ids,
                    }),
                    &governance,
                )
                .await?;
                tx.commit().await.map_err(|commit_error| {
                    super::db_err("decision learning refusal", commit_error)
                })?;
                return Err((
                    StatusCode::UNPROCESSABLE_ENTITY,
                    Json(json!({"error":"unqualified_decision_learning"})),
                ));
            }
            Err(error) => {
                recommendation_tx
                    .rollback()
                    .await
                    .map_err(|rollback_error| {
                        super::db_err("decision recommendation savepoint rollback", rollback_error)
                    })?;
                return Err(learning_error(error));
            }
        }
    }
    recommendation_tx
        .commit()
        .await
        .map_err(|error| super::db_err("decision recommendation savepoint", error))?;
    let mut evidence = json!({
        "event_kind":kind,
        "sequence":stored.head.sequence,
        "event_hash":stored.head.event_hash,
        "learning_influence_episode_ids":body.learning_influence_episode_ids,
    });
    if let Some(authority) = human_authority {
        evidence["human_authority"] = authority;
    }
    receipt(
        &mut tx,
        company_id,
        &actor,
        "decision_episode_event_appended",
        episode_id,
        evidence,
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("decision command commit", error))?;
    Ok(Json(
        json!({"episode":stored,"learning_influences":influences}),
    ))
}

async fn get_episode(
    State(state): State<ConsoleState>,
    Path((company_id, episode_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| super::db_err("decision read", error))?;
    super::http_ops::require_company_decision_read_principal_tx(&mut tx, company_id, &headers)
        .await?;
    let stored = PostgresDecisionEpisodeRepository::load_tx(&mut tx, company_id, episode_id)
        .await
        .map_err(store_error)?;
    let learning_influences =
        PostgresDecisionLearningConsumer::load_for_decision_tx(&mut tx, company_id, episode_id)
            .await
            .map_err(learning_error)?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("decision read commit", error))?;
    Ok(Json(
        json!({"episode":stored,"learning_influences":learning_influences}),
    ))
}

async fn list_qualified_learnings(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| super::db_err("qualified decision learning read", error))?;
    super::http_ops::require_company_decision_read_principal_tx(&mut tx, company_id, &headers)
        .await?;
    let learnings = PostgresDecisionLearningConsumer::list_qualified_tx(&mut tx, company_id)
        .await
        .map_err(learning_error)?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("qualified decision learning read commit", error))?;
    Ok(Json(
        json!({"learnings":learnings,"has_policy_authority":false}),
    ))
}

#[derive(Deserialize)]
struct DecisionEpisodeQuery {
    task_id: Option<Uuid>,
}

async fn list_episodes(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Query(query): Query<DecisionEpisodeQuery>,
) -> Result<Json<Value>, ApiError> {
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| super::db_err("decision list", error))?;
    super::http_ops::require_company_decision_read_principal_tx(&mut tx, company_id, &headers)
        .await?;
    let episodes = match query.task_id {
        Some(task_id) => {
            PostgresDecisionEpisodeRepository::list_for_task_tx(&mut tx, company_id, task_id).await
        }
        None => PostgresDecisionEpisodeRepository::list_tx(&mut tx, company_id).await,
    }
    .map_err(store_error)?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("decision list commit", error))?;
    Ok(Json(json!({"episodes":episodes})))
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::{header, Request, StatusCode};
    use serde_json::json;
    use tower::ServiceExt;
    use uuid::Uuid;

    use super::*;

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn authenticated_operator_can_create_and_read_a_decision_episode(pool: sqlx::PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,'Decision HTTP') RETURNING id",
        )
        .bind(format!("decision-http-{0}", Uuid::new_v4()))
        .fetch_one(&pool)
        .await
        .unwrap();
        let bootstrap =
            super::super::work_package_api::bootstrap_owner_principal(&pool, company_id, true)
                .await
                .unwrap();
        let token = bootstrap["principal_token"].as_str().unwrap();
        let state = ConsoleState::new("/tmp/decision-http".into(), Some(pool.clone()));
        let admission = super::super::http_api::VerifiedMutationAdmission {
            company_id,
            actor: "owner".into(),
            platform_authority: false,
        };
        let opened_at = chrono::Utc::now();
        let episode_id = Uuid::new_v4();
        let payload = json!({
            "decision_key": "capacity:next-week",
            "open": {
                "episode_id": episode_id,
                "company_id": company_id,
                "task_id": null,
                "goal_id": null,
                "dri_ref": "role:engineering-lead",
                "opened_by": "owner",
                "question": "Where should next week's engineering capacity go?",
                "objective": "Reduce the highest-value constraint.",
                "expected_outcomes": [{
                    "metric": "blocked_customer_hours",
                    "direction": "decrease",
                    "target": null,
                    "evaluation_note": "Compare after one week."
                }],
                "alternatives": [
                    {"key":"reliability","label":"Reliability"},
                    {"key":"onboarding","label":"Onboarding"}
                ],
                "context_digest": format!("sha256:{}", "a".repeat(64)),
                "policy_version": "capacity.v1",
                "policy_digest": format!("sha256:{}", "b".repeat(64)),
                "outcome_horizon_at": opened_at + chrono::Duration::days(7),
                "opened_at": opened_at
            }
        });
        let app = router().layer(axum::Extension(admission)).with_state(state);
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!(
                        "/api/company/companies/{company_id}/decision-episodes"
                    ))
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        token,
                    )
                    .header("Idempotency-Key", "decision-http-create-1")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);

        let invalid_resolution = json!({
            "command": {
                "command": "resolve",
                "body": {
                    "option_key": "reliability",
                    "mode": "automated",
                    "decided_by": "owner",
                    "authority_ref": "approval:not-yet-bound",
                    "decided_at": opened_at
                }
            }
        });
        let refused = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!(
                        "/api/company/companies/{company_id}/decision-episodes/{episode_id}/commands"
                    ))
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        token,
                    )
                    .header("Idempotency-Key", "decision-http-invalid-resolution")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(invalid_resolution.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(refused.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let refusal_receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 \
             AND action='decision_episode_command_refused' AND subject_id=$2",
        )
        .bind(company_id)
        .bind(episode_id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(refusal_receipts, 1);

        for (key, command) in [
            (
                "intervention",
                json!({"command":"record_human_intervention","body":{
                    "kind":"confirm","selected_option_key":"reliability","actor_ref":"owner",
                    "rationale":"Choose reliability.","reason_codes":["risk_judgment"],
                    "missing_context":[],"evidence_refs":[],"intervened_at":opened_at,
                }}),
            ),
            (
                "hybrid-resolution",
                json!({"command":"resolve","body":{
                    "option_key":"reliability","mode":"hybrid","decided_by":"owner",
                    "authority_ref":"claimed-human-authority","decided_at":opened_at,
                }}),
            ),
        ] {
            let refused = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri(format!(
                            "/api/company/companies/{company_id}/decision-episodes/{episode_id}/commands"
                        ))
                        .header(
                            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                            token,
                        )
                        .header("Idempotency-Key", key)
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(json!({"command":command}).to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(refused.status(), StatusCode::FORBIDDEN, "{key}");
        }
        let human_refusal_kinds: Vec<String> = sqlx::query_scalar(
            "SELECT payload->>'event_kind' FROM governance_events WHERE company_id=$1 \
             AND action='decision_episode_command_refused' AND subject_id=$2 \
             AND payload->>'code'='approval_human_membership_required' ORDER BY 1",
        )
        .bind(company_id)
        .bind(episode_id.to_string())
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            human_refusal_kinds,
            ["decision_resolved", "human_intervention_recorded"]
        );

        let recommendation = json!({
            "command": {
                "command": "record_recommendation",
                "body": {
                    "option_key": "reliability",
                    "rationale": "Largest measured constraint.",
                    "confidence": 0.8,
                    "evidence_refs": ["metric:blocked-hours"],
                    "recommended_at": opened_at
                }
            }
        });
        let appended = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!(
                        "/api/company/companies/{company_id}/decision-episodes/{episode_id}/commands"
                    ))
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        token,
                    )
                    .header("Idempotency-Key", "decision-http-recommendation")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(recommendation.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(appended.status(), StatusCode::OK);

        let loaded = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!(
                        "/api/company/companies/{company_id}/decision-episodes/{episode_id}"
                    ))
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        token,
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(loaded.status(), StatusCode::OK);

        let listed = app
            .oneshot(
                Request::builder()
                    .uri(format!(
                        "/api/company/companies/{company_id}/decision-episodes"
                    ))
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        token,
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(listed.status(), StatusCode::OK);
    }
}
