use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::types::{BigDecimal, Json as SqlxJson};
use sqlx::{Postgres, Transaction};
use std::str::FromStr;
use uuid::Uuid;

use super::super::flywheel_selector::{
    exploration::EffectiveExplorationAssignment, FlywheelRecommendation,
};

/// Persist a complete bounded slate in the same transaction as its selection
/// decision. Candidate rows precede the sealing header because the deferred FK
/// and insert trigger make a slate impossible to extend after it is sealed.
pub(crate) async fn persist_selection_slate_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    decision_id: Uuid,
    selected_task_id: Uuid,
    candidates: &[FlywheelRecommendation],
    eligible_candidate_count: i32,
    context_digest: &str,
    canary_assignment: Option<(EffectiveExplorationAssignment, String)>,
) -> Result<Uuid, sqlx::Error> {
    if candidates.is_empty() || candidates.len() > 50 {
        return Err(sqlx::Error::Protocol(
            "selection slate must contain 1..=50 candidates".into(),
        ));
    }
    if eligible_candidate_count < candidates.len() as i32
        || context_digest.len() != 64
        || !context_digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
    {
        return Err(sqlx::Error::Protocol(
            "selection slate total or context digest is invalid".into(),
        ));
    }
    let selected_index = candidates
        .iter()
        .position(|candidate| candidate.task_id == selected_task_id)
        .ok_or_else(|| sqlx::Error::Protocol("selected task is absent from slate".into()))?;
    let evaluated_at = candidates[0].evaluated_at;
    let selector_version = candidates[0].selector_version;
    if candidates.iter().any(|candidate| {
        candidate.evaluated_at != evaluated_at || candidate.selector_version != selector_version
    }) {
        return Err(sqlx::Error::Protocol(
            "selection slate mixes selector evaluations".into(),
        ));
    }

    let slate_id = Uuid::new_v4();
    for (index, candidate) in candidates.iter().enumerate() {
        let components =
            serde_json::to_value(&candidate.score_components).unwrap_or_else(|_| json!([]));
        let digest = format!("{:x}", Sha256::digest(components.to_string().as_bytes()));
        sqlx::query(
            r#"INSERT INTO public.company_flywheel_selection_slate_candidates
               (company_id,slate_id,task_id,rank,selected,agent_ref,score,
                score_components,score_components_digest,required_skills,matched_skills,
                capability_fit,evidence_status,evidence_snapshot_digest,
                selector_version,evaluated_at,advisory_only)
               VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,true)"#,
        )
        .bind(company_id)
        .bind(slate_id)
        .bind(candidate.task_id)
        .bind((index + 1) as i16)
        .bind(index == selected_index)
        .bind(&candidate.agent_ref)
        .bind(candidate.score)
        .bind(SqlxJson(components))
        .bind(digest)
        .bind(SqlxJson(json!(candidate.required_skills)))
        .bind(SqlxJson(json!(candidate.matched_skills)))
        .bind(&candidate.capability_fit)
        .bind(&candidate.bead_evidence.status)
        .bind(&candidate.bead_evidence.snapshot_digest)
        .bind(candidate.selector_version)
        .bind(candidate.evaluated_at)
        .execute(&mut **tx)
        .await?;
    }

    let returned_count = candidates.len() as i16;
    let truncated = eligible_candidate_count > i32::from(returned_count);
    let truncation_rule = if truncated {
        json!({
            "kind":"top_k_score_desc_task_id_asc",
            "limit":returned_count,
            "eligible_total":eligible_candidate_count,
            "omitted_count":eligible_candidate_count-i32::from(returned_count),
        })
    } else {
        json!({"kind":"complete_eligible_slate"})
    };
    sqlx::query(
        r#"INSERT INTO public.company_flywheel_selection_slates
           (id,company_id,decision_id,selected_task_id,selected_rank,
            selector_version,evaluated_at,eligible_candidate_count,
            returned_candidate_count,truncated,truncation_rule,advisory_only)
           VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,true)"#,
    )
    .bind(slate_id)
    .bind(company_id)
    .bind(decision_id)
    .bind(selected_task_id)
    .bind((selected_index + 1) as i16)
    .bind(selector_version)
    .bind(evaluated_at)
    .bind(eligible_candidate_count)
    .bind(returned_count)
    .bind(truncated)
    .bind(SqlxJson(truncation_rule.clone()))
    .execute(&mut **tx)
    .await?;

    let candidate_ids = candidates
        .iter()
        .map(|candidate| candidate.task_id)
        .collect::<Vec<_>>();
    let (assignment, evidence_context_digest) = match canary_assignment {
        Some((assignment, slate_context_digest)) => {
            if assignment.propensities.len() != candidates.len()
                || slate_context_digest.len() != 64
                || !slate_context_digest
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
            {
                return Err(sqlx::Error::Protocol(
                    "canary assignment does not match its immutable slate".into(),
                ));
            }
            // The database independently recomputes this slate digest from the
            // sealed candidates. The decision context remains the exact chosen
            // task context for outcome lineage and backwards-compatible reads.
            (assignment, context_digest)
        }
        None => (
            super::super::flywheel_selector::exploration::evaluate_assignment(
                company_id,
                selected_task_id,
                &candidate_ids,
                context_digest,
                evaluated_at,
                None,
            ),
            context_digest,
        ),
    };
    let exploration_id = Uuid::new_v4();
    for ((index, candidate), propensity) in candidates
        .iter()
        .enumerate()
        .zip(assignment.propensities.iter())
    {
        let score_components =
            serde_json::to_value(&candidate.score_components).unwrap_or_else(|_| json!([]));
        let score_components_digest = format!(
            "{:x}",
            Sha256::digest(score_components.to_string().as_bytes())
        );
        let feature_payload = json!({
            "schema":assignment.feature_schema_version,
            "task_id":candidate.task_id,
            "rank":index+1,
            "agent_ref":candidate.agent_ref,
            "score":candidate.score,
            "score_components":score_components,
            "score_components_digest":score_components_digest,
            "required_skills":candidate.required_skills,
            "matched_skills":candidate.matched_skills,
            "capability_fit":candidate.capability_fit,
            "evidence_status":candidate.bead_evidence.status,
            "evidence_snapshot_digest":candidate.bead_evidence.snapshot_digest,
            "omissions":[
                "task_title",
                "advisory_context_payload",
                "bead_gate_payload",
                "bead_capacity_payload"
            ]
        });
        let feature_canonical = feature_payload.to_string();
        let feature_digest = format!("{:x}", Sha256::digest(feature_canonical.as_bytes()));
        let probability = BigDecimal::from_str(&propensity.probability)
            .map_err(|error| sqlx::Error::Protocol(error.to_string()))?;
        sqlx::query(
            r#"INSERT INTO public.company_flywheel_exploration_propensities
               (company_id,exploration_decision_id,slate_id,task_id,rank,selected,
                propensity,feature_schema_version,feature_digest,feature_canonical,feature_payload)
               VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)"#,
        )
        .bind(company_id)
        .bind(exploration_id)
        .bind(slate_id)
        .bind(propensity.task_id)
        .bind(propensity.rank)
        .bind(propensity.selected)
        .bind(probability)
        .bind(&assignment.feature_schema_version)
        .bind(feature_digest)
        .bind(feature_canonical)
        .bind(SqlxJson(feature_payload))
        .execute(&mut **tx)
        .await?;
    }
    let rng_draw = assignment
        .rng_draw
        .as_deref()
        .map(BigDecimal::from_str)
        .transpose()
        .map_err(|error| sqlx::Error::Protocol(error.to_string()))?;
    let policy_canonical = assignment.policy_snapshot.to_string();
    sqlx::query(
        r#"INSERT INTO public.company_flywheel_exploration_decisions
           (id,company_id,selection_decision_id,slate_id,chosen_task_id,chosen_rank,
            policy_version,feature_schema_version,action_identity_version,
            policy_snapshot,policy_canonical,policy_hash,context_digest,assignment_mode,fallback_reason,
            rng_algorithm,rng_seed,rng_draw,decision_time,expires_at,operator_response,
            eligible_candidate_count,returned_candidate_count,truncated,truncation_rule,
            advisory_only,changes_selector_score,changes_admission)
           VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,
                  $19,$20,$21,$22,$23,$24,$25,true,false,false)"#,
    )
    .bind(exploration_id)
    .bind(company_id)
    .bind(decision_id)
    .bind(slate_id)
    .bind(selected_task_id)
    .bind((selected_index + 1) as i16)
    .bind(&assignment.policy_version)
    .bind(&assignment.feature_schema_version)
    .bind(&assignment.action_identity_version)
    .bind(SqlxJson(assignment.policy_snapshot))
    .bind(policy_canonical)
    .bind(&assignment.policy_hash)
    .bind(evidence_context_digest)
    .bind(&assignment.assignment_mode)
    .bind(&assignment.fallback_reason)
    .bind(&assignment.rng_algorithm)
    .bind(&assignment.rng_seed)
    .bind(rng_draw)
    .bind(evaluated_at)
    .bind(assignment.expires_at)
    .bind(&assignment.operator_response)
    .bind(eligible_candidate_count)
    .bind(returned_count)
    .bind(truncated)
    .bind(SqlxJson(truncation_rule))
    .execute(&mut **tx)
    .await?;
    Ok(slate_id)
}
