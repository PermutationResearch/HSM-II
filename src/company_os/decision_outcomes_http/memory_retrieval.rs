use axum::{http::StatusCode, Json};
use company_os_api::decision_episodes::VerifyMemoryRetrievalUse;
use company_os_core::{
    decision_episode::{
        DecisionEvent, DecisionMode, InterventionKind, OutcomeObservation, OutcomeStatus,
        OutcomeValue, ProvenanceClass, RecommendationModelProvenance,
    },
    decision_episode_store::{DecisionEpisodeHead, PostgresDecisionEpisodeRepository},
};
use serde_json::{json, Value};
use sqlx::{FromRow, Postgres, Transaction};
use uuid::Uuid;

use crate::company_os::{
    agent_oversight::role_is_owner_or_admin, db_err,
    tool_call_approvals::active_human_decider_authority_tx,
};

use super::{store_error, ApiError};

#[cfg(test)]
mod tests;

pub(super) struct VerifiedMemoryUse {
    pub(super) head: DecisionEpisodeHead,
    pub(super) evidence: Value,
}

#[derive(FromRow)]
struct TerminalResult {
    terminal_generation: i64,
    receipt_hash: String,
    run_id: Option<Uuid>,
}

pub(super) async fn verify_use_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    episode_id: Uuid,
    actor: &str,
    governance: &Value,
    observation: &OutcomeObservation,
    use_ref: &VerifyMemoryRetrievalUse,
) -> Result<VerifiedMemoryUse, ApiError> {
    let human = active_human_decider_authority_tx(tx, company_id, actor, governance)
        .await
        .map_err(|error| db_err("memory retrieval verification authority", error))?
        .filter(|authority| role_is_owner_or_admin(&authority.role))
        .ok_or_else(|| {
            (
                StatusCode::FORBIDDEN,
                Json(json!({"error":"human_owner_or_admin_required"})),
            )
        })?;
    if observation.status != OutcomeStatus::Mature
        || !observation.measures.iter().any(|measure| {
            matches!(
                &measure.value,
                OutcomeValue::Known {
                    provenance: ProvenanceClass::Observed,
                    ..
                }
            )
        })
    {
        return Err(refuse("mature_observed_result_required"));
    }

    let episode = PostgresDecisionEpisodeRepository::load_tx(tx, company_id, episode_id)
        .await
        .map_err(store_error)?;
    let task_id = episode
        .document
        .open
        .task_id
        .ok_or_else(|| refuse("decision_task_required"))?;
    let events = &episode.document.events;
    let accepted = accepted_recommendation(events, use_ref.inference_receipt_id)
        .ok_or_else(|| refuse("memory_retrieval_recommendation_not_confirmed"))?;
    let terminal = sqlx::query_as::<_, TerminalResult>(
        r#"SELECT terminal.terminal_generation, terminal.receipt_hash, terminal.run_id
             FROM company_terminal_receipts terminal
             JOIN tasks task ON task.company_id=terminal.company_id AND task.id=terminal.task_id
             JOIN company_decision_episode_events resolution ON resolution.company_id=terminal.company_id
                  AND resolution.episode_id=$4 AND resolution.sequence=$5
                  AND resolution.event_kind='decision_resolved'
            WHERE terminal.company_id=$1 AND terminal.task_id=$2 AND terminal.id=$3
              AND terminal.receipt_kind='terminal_settled'
              AND task.state=terminal.terminal_state
              AND task.terminal_generation=terminal.terminal_generation
              AND task.terminal_run_id IS NOT DISTINCT FROM terminal.run_id
              AND terminal.created_at>=resolution.recorded_at
              AND terminal.created_at<=$6
              AND (terminal.run_id IS NULL OR EXISTS (
                  SELECT 1 FROM agent_runs run
                   WHERE run.company_id=terminal.company_id AND run.task_id=terminal.task_id
                     AND run.id=terminal.run_id AND run.status='success'
                     AND run.started_at>=resolution.recorded_at
              ))
              AND company_flywheel_verify_terminal_receipt_prefix(terminal.company_id,terminal.sequence)"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(use_ref.terminal_receipt_id)
    .bind(episode_id)
    .bind(accepted.resolution_sequence)
    .bind(observation.observed_at)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| db_err("verify memory retrieval task result", error))?
    .ok_or_else(|| refuse("verified_task_terminal_receipt_required"))?;

    let receipt: Value = sqlx::query_scalar(
        r#"SELECT payload FROM governance_events
            WHERE company_id=$1 AND id=$2 AND action='decision_codex_inference_completed'
              AND origin='system' AND payload->>'provider'='codex'
              AND subject_type='decision_episode' AND subject_id=$3
              AND payload->>'task_id'=$4 AND payload->>'input_digest'=$5"#,
    )
    .bind(company_id)
    .bind(use_ref.inference_receipt_id)
    .bind(episode_id.to_string())
    .bind(task_id.to_string())
    .bind(&accepted.provenance.input_digest)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| db_err("load memory retrieval inference receipt", error))?
    .ok_or_else(|| refuse("memory_retrieval_inference_receipt_required"))?;
    let memory_id = use_ref.memory_id.to_string();
    let content_digest = receipt["memory_evidence"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|entry| {
            entry["memory_id"].as_str() == Some(memory_id.as_str())
                && entry["version"].as_i64() == Some(i64::from(use_ref.version))
        })
        .and_then(|entry| entry["content_digest"].as_str())
        .filter(|digest| {
            digest.strip_prefix("sha256:").is_some_and(|hex| {
                hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            })
        })
        .ok_or_else(|| refuse("memory_version_not_in_recommendation"))?;

    Ok(VerifiedMemoryUse {
        head: episode.head,
        evidence: json!({
            "episode_id":episode_id,
            "task_id":task_id,
            "inference_receipt_id":use_ref.inference_receipt_id,
            "recommendation_sequence":accepted.recommendation_sequence,
            "observation_id":observation.observation_id,
            "terminal_receipt_id":use_ref.terminal_receipt_id,
            "terminal_generation":terminal.terminal_generation,
            "terminal_receipt_hash":terminal.receipt_hash,
            "run_id":terminal.run_id,
            "memory_id":use_ref.memory_id,
            "version":use_ref.version,
            "content_digest":content_digest,
            "verifier_membership_id":human.membership_id
        }),
    })
}

struct AcceptedRecommendation<'a> {
    provenance: &'a RecommendationModelProvenance,
    recommendation_sequence: i64,
    resolution_sequence: i64,
}

fn accepted_recommendation(
    events: &[DecisionEvent],
    inference_receipt_id: Uuid,
) -> Option<AcceptedRecommendation<'_>> {
    let (resolution_index, resolution) =
        events
            .iter()
            .enumerate()
            .find_map(|(index, event)| match event {
                DecisionEvent::DecisionResolved(resolution) => Some((index, resolution)),
                _ => None,
            })?;
    if !matches!(resolution.mode, DecisionMode::Human | DecisionMode::Hybrid) {
        return None;
    }
    let preceding = &events[..resolution_index];
    let (recommendation_index, recommendation) =
        preceding
            .iter()
            .enumerate()
            .rev()
            .find_map(|(index, event)| match event {
                DecisionEvent::RecommendationRecorded(recommendation) => {
                    Some((index, recommendation))
                }
                _ => None,
            })?;
    let provenance = recommendation.model_provenance.as_ref()?;
    if provenance.provider != "codex"
        || provenance.inference_receipt_id != inference_receipt_id
        || recommendation.option_key != resolution.option_key
    {
        return None;
    }

    let intervention = preceding[recommendation_index + 1..]
        .iter()
        .rev()
        .find_map(|event| match event {
            DecisionEvent::HumanInterventionRecorded(intervention) => Some(intervention),
            _ => None,
        })?;
    let receipt_ref = format!("governance:{inference_receipt_id}");
    if intervention.kind != InterventionKind::Confirm
        || intervention.actor_ref != resolution.decided_by
        || intervention.selected_option_key.as_deref() != Some(resolution.option_key.as_str())
        || !intervention.evidence_refs.contains(&receipt_ref)
    {
        return None;
    }
    Some(AcceptedRecommendation {
        provenance,
        recommendation_sequence: recommendation_index as i64 + 1,
        resolution_sequence: resolution_index as i64 + 1,
    })
}

fn refuse(code: &'static str) -> ApiError {
    (
        StatusCode::UNPROCESSABLE_ENTITY,
        Json(json!({"error":code})),
    )
}
