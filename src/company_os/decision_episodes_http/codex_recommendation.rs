use axum::extract::{Extension, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use chrono::Utc;
use company_os_core::database::begin_tenant_transaction;
use company_os_core::decision_episode::{
    DecisionCommand, Recommendation, RecommendationModelProvenance,
};
use company_os_core::decision_episode_store::{
    DecisionEpisodeHead, PostgresDecisionEpisodeRepository,
};
use hsm_api_contract::extension::canonical_input_digest;
use serde_json::{json, Value};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::company_os::{
    agent_oversight::role_is_owner_or_admin,
    http_api::{
        lock_mutation_authority_tx, revalidate_mutation_admission_tx, VerifiedMutationAdmission,
    },
    tool_call_approvals::active_human_decider_authority_tx,
    tool_catalog::record_governed_receipt_returning_id_tx,
    work_package_governance::SCOPE_TASKS,
};
use crate::console::ConsoleState;

use super::{
    codex, codex_memory, idempotency_key, no_db, receipt, register_request, store_error, ApiError,
};

pub(super) async fn recommend_with_codex(
    State(state): State<ConsoleState>,
    Path((company_id, episode_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
) -> Result<Json<Value>, ApiError> {
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let key = idempotency_key(&headers)?;

    let (mut tx, actor, governance) =
        codex_recommendation_admission_tx(pool, company_id, &headers, &admission).await?;
    let context = recommendation_context(&mut tx, company_id, episode_id).await?;
    let request = json!({
        "task_id": context.task_id,
        "head": context.head,
        "input_digest": context.input_digest,
        "memory_evidence": context.memory_evidence
    });
    if !register_request(
        &mut tx,
        company_id,
        &format!("decision_codex_recommendation:{episode_id}"),
        key,
        &request,
    )
    .await?
    {
        return Err(problem(StatusCode::CONFLICT, "duplicate_idempotency_key"));
    }
    receipt(
        &mut tx,
        company_id,
        &actor,
        "decision_codex_recommendation_requested",
        episode_id,
        request,
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| database_error("commit Codex recommendation request", error))?;

    let result = codex::recommend(&context.input).await.and_then(|answer| {
        if context.option_keys.contains(&answer.option_key) {
            Ok(answer)
        } else {
            Err("codex_recommendation_unknown_option")
        }
    });

    let (mut tx, actor, governance) =
        codex_recommendation_admission_tx(pool, company_id, &headers, &admission).await?;
    let current = recommendation_context(&mut tx, company_id, episode_id).await?;
    let answer = match result {
        _ if current.head != context.head || current.input_digest != context.input_digest => {
            refuse_recommendation(
                tx,
                company_id,
                episode_id,
                &actor,
                &governance,
                "decision_recommendation_context_changed",
            )
            .await?;
            return Err(problem(
                StatusCode::CONFLICT,
                "decision_recommendation_context_changed",
            ));
        }
        Ok(answer) => answer,
        Err(code) => {
            refuse_recommendation(tx, company_id, episode_id, &actor, &governance, code).await?;
            let status = match code {
                "codex_recommendation_unconfigured" => StatusCode::SERVICE_UNAVAILABLE,
                "codex_recommendation_timeout" => StatusCode::GATEWAY_TIMEOUT,
                _ => StatusCode::BAD_GATEWAY,
            };
            return Err(problem(status, code));
        }
    };

    let inference_receipt_id = record_governed_receipt_returning_id_tx(
        &mut tx,
        company_id,
        &actor,
        "decision_codex_inference_completed",
        "decision_episode",
        &episode_id.to_string(),
        json!({
            "task_id": context.task_id,
            "input_head": context.head,
            "provider": "codex",
            "requested_model": answer.requested_model,
            "reported_model": answer.reported_model,
            "checkpoint": null,
            "provider_thread_id": answer.provider_thread_id,
            "input_digest": context.input_digest,
            "output_digest": answer.output_digest,
            "memory_evidence": context.memory_evidence
        }),
        &governance,
    )
    .await?;
    let recommendation = DecisionCommand::RecordRecommendation(Recommendation {
        option_key: answer.option_key,
        rationale: answer.rationale,
        confidence: answer.confidence,
        evidence_refs: vec![format!("governance:{inference_receipt_id}")],
        recommended_at: Utc::now(),
        model_provenance: Some(RecommendationModelProvenance {
            provider: "codex".into(),
            requested_model: answer.requested_model,
            reported_model: answer.reported_model,
            checkpoint: None,
            provider_thread_id: answer.provider_thread_id,
            inference_receipt_id,
            input_digest: context.input_digest,
            output_digest: answer.output_digest,
        }),
    });
    let episode = PostgresDecisionEpisodeRepository::append_if_head_tx(
        &mut tx,
        company_id,
        episode_id,
        recommendation,
        &context.head,
    )
    .await
    .map_err(store_error)?;
    tx.commit()
        .await
        .map_err(|error| database_error("commit Codex recommendation", error))?;
    Ok(Json(json!({"episode": episode})))
}

struct RecommendationContext {
    head: DecisionEpisodeHead,
    task_id: Uuid,
    input: Value,
    input_digest: String,
    memory_evidence: Vec<codex_memory::CodexMemoryReference>,
    option_keys: Vec<String>,
}

async fn recommendation_context(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    episode_id: Uuid,
) -> Result<RecommendationContext, ApiError> {
    let episode = PostgresDecisionEpisodeRepository::load_tx(tx, company_id, episode_id)
        .await
        .map_err(store_error)?;
    if episode.snapshot.resolution.is_some() {
        return Err(problem(StatusCode::CONFLICT, "decision_already_resolved"));
    }
    let open = episode.document.open;
    let task_id = open
        .task_id
        .ok_or_else(|| problem(StatusCode::UNPROCESSABLE_ENTITY, "decision_task_required"))?;
    let (title, specification) = sqlx::query_as::<_, (String, Option<String>)>(
        "SELECT title,specification FROM tasks WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| database_error("Codex recommendation task", error))?
    .ok_or_else(|| problem(StatusCode::NOT_FOUND, "decision_task_not_found"))?;
    let query = format!("{title}\n{}", open.question);
    let mut input = json!({
        "task": {"title": title, "specification": specification},
        "decision": {
            "question": open.question,
            "objective": open.objective,
            "alternatives": open.alternatives,
            "expected_outcomes": open.expected_outcomes
        }
    });
    let memory_evidence =
        codex_memory::append_evidence(tx, company_id, task_id, &query, &mut input)
            .await
            .map_err(|error| database_error("Codex recommendation memory", error))?;
    Ok(RecommendationContext {
        head: episode.head,
        task_id,
        input_digest: canonical_input_digest(&input),
        memory_evidence,
        input,
        option_keys: open
            .alternatives
            .into_iter()
            .map(|option| option.key)
            .collect(),
    })
}

async fn codex_recommendation_admission_tx<'a>(
    pool: &'a PgPool,
    company_id: Uuid,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
) -> Result<(Transaction<'a, Postgres>, String, Value), ApiError> {
    admission.require_company(company_id)?;
    let mut tx = begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| database_error("Codex recommendation admission", error))?;
    lock_mutation_authority_tx(&mut tx, company_id, SCOPE_TASKS).await?;
    let (actor, mut governance) =
        revalidate_mutation_admission_tx(&mut tx, headers, admission, SCOPE_TASKS).await?;
    let authority = active_human_decider_authority_tx(&mut tx, company_id, &actor, &governance)
        .await
        .map_err(|error| database_error("Codex recommendation human authority", error))?
        .filter(|authority| role_is_owner_or_admin(&authority.role))
        .ok_or_else(|| problem(StatusCode::FORBIDDEN, "human_owner_or_admin_required"))?;
    governance["human_authority"] =
        json!({"membership_id": authority.membership_id, "role": authority.role});
    Ok((tx, actor, governance))
}

async fn refuse_recommendation(
    mut tx: Transaction<'_, Postgres>,
    company_id: Uuid,
    episode_id: Uuid,
    actor: &str,
    governance: &Value,
    code: &'static str,
) -> Result<(), ApiError> {
    receipt(
        &mut tx,
        company_id,
        actor,
        "decision_codex_recommendation_refused",
        episode_id,
        json!({"code": code}),
        governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| database_error("commit Codex recommendation refusal", error))
}

fn database_error(context: &str, error: sqlx::Error) -> ApiError {
    crate::company_os::db_err(context, error)
}

fn problem(status: StatusCode, code: &'static str) -> ApiError {
    (status, Json(json!({"error": code})))
}
