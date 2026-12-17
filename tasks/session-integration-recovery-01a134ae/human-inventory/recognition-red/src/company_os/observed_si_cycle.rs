use sqlx::PgPool;
use uuid::Uuid;

#[derive(sqlx::FromRow)]
struct CompleteCycleCandidate {
    company_id: Uuid,
    source_run_id: Uuid,
    source_trace_id: Uuid,
    failure_event_id: Uuid,
    proposal_id: Uuid,
    eval_run_id: Uuid,
    ratchet_id: Uuid,
    promotion_id: Uuid,
    exposure_run_id: Uuid,
    exposure_trace_id: Uuid,
    outcome_apply_id: Uuid,
}

pub(crate) async fn finalize_complete_cycles(
    pool: &PgPool,
    limit: i64,
) -> Result<u64, sqlx::Error> {
    let candidates = sqlx::query_as::<_, CompleteCycleCandidate>(
        r#"SELECT proposal.company_id,
                  source_trace.run_id AS source_run_id,
                  source_trace.id AS source_trace_id,
                  failure.id AS failure_event_id,
                  proposal.id AS proposal_id,
                  eval.id AS eval_run_id,
                  ratchet.id AS ratchet_id,
                  promotion.id AS promotion_id,
                  exposure.run_id AS exposure_run_id,
                  exposure.id AS exposure_trace_id,
                  apply.id AS outcome_apply_id
           FROM self_improvement_proposals proposal
           JOIN run_failure_events failure
             ON failure.company_id=proposal.company_id
            AND failure.id=proposal.failure_event_id
           JOIN agent_run_traces source_trace
             ON source_trace.company_id=proposal.company_id
            AND source_trace.id=proposal.trace_id
            AND source_trace.run_id=failure.run_id
            AND source_trace.failure_class=failure.failure_class
           JOIN agent_runs_stored source_run
             ON source_run.company_id=proposal.company_id
            AND source_run.id=source_trace.run_id
           JOIN trace_skill_promotions promotion
             ON promotion.company_id=proposal.company_id
            AND promotion.trace_id=source_trace.id
            AND promotion.self_improvement_proposal_id=proposal.id
            AND promotion.status='promoted'
           JOIN company_skills skill
             ON skill.company_id=proposal.company_id
            AND skill.id=promotion.promoted_skill_id
           JOIN self_improvement_applies apply
             ON apply.company_id=proposal.company_id
            AND apply.proposal_id=proposal.id
            AND apply.outcome='applied'
            AND apply.effectiveness_matured_at IS NOT NULL
            AND apply.rollback_eligible
           JOIN LATERAL (
               SELECT run.id,run.pack_id
                 FROM si_eval_runs run
                WHERE run.company_id=proposal.company_id
                  AND run.proposal_id=proposal.id
                  AND run.stage='trace_replay' AND run.passed
                ORDER BY run.created_at DESC,run.id DESC LIMIT 1
           ) eval ON true
           JOIN LATERAL (
               SELECT bound.id
                 FROM company_quality_ratchet bound
                WHERE bound.company_id=proposal.company_id
                  AND bound.metric='failure_class_7d'
                  AND bound.metric_key=failure.failure_class
                  AND bound.dataset_content_hash=repeat('0',64)
                  AND bound.direction IN ('establish','raise')
                ORDER BY bound.created_at DESC,bound.id DESC LIMIT 1
           ) ratchet ON true
           JOIN LATERAL (
               SELECT trace.id,trace.run_id
                 FROM agent_run_traces trace
                 JOIN agent_runs_stored run
                   ON run.company_id=trace.company_id AND run.id=trace.run_id
                WHERE trace.company_id=proposal.company_id
                  AND trace.created_at>promotion.verified_at
                  AND trace.outcome='success' AND run.status='success'
                  AND trace.skill_snapshot_skill_id=skill.id
                  AND trace.skill_snapshot_version=skill.version
                  AND trace.skill_snapshot_content_sha256=skill.content_sha256
                  AND trace.context_snapshot->'canonical_skill'->>'skill_id'=skill.id::text
                  AND trace.context_snapshot->'canonical_skill'->>'version'=skill.version
                  AND trace.context_snapshot->'canonical_skill'->>'content_sha256'=skill.content_sha256
                  AND EXISTS (SELECT 1 FROM agent_run_trace_steps step WHERE step.trace_id=trace.id)
                  AND EXISTS (
                      SELECT 1 FROM governance_events_stored receipt
                       WHERE receipt.company_id=trace.company_id
                         AND receipt.origin='system'
                         AND receipt.action='canonical_skill_context_exposed'
                         AND receipt.subject_type='agent_run'
                         AND receipt.subject_id=trace.run_id::text
                         AND receipt.payload->>'trace_id'=trace.id::text
                         AND receipt.payload->>'skill_id'=skill.id::text
                         AND receipt.payload->>'version'=skill.version
                         AND receipt.payload->>'content_sha256'=skill.content_sha256
                  )
                ORDER BY trace.created_at,trace.id LIMIT 1
           ) exposure ON true
           WHERE proposal.status='applied'
             AND source_run.status IN ('error','timeout','cancelled')
             AND source_run.finished_at IS NOT NULL
             AND source_trace.outcome IN ('error','timeout','cancelled')
             AND EXISTS (SELECT 1 FROM agent_run_trace_steps step WHERE step.trace_id=source_trace.id)
             AND NOT EXISTS (
                 SELECT 1 FROM company_observed_si_cycles cycle
                  WHERE cycle.company_id=proposal.company_id
                    AND cycle.source_trace_id=source_trace.id
                    AND cycle.proposal_id=proposal.id
                    AND cycle.promotion_id=promotion.id
             )
             AND EXISTS (
                 SELECT 1 FROM governance_events_stored receipt
                  WHERE receipt.company_id=proposal.company_id AND receipt.origin='system'
                    AND receipt.action='trace_skill_proposed'
                    AND receipt.subject_type='trace_skill_promotion'
                    AND receipt.subject_id=promotion.id::text
                    AND receipt.payload->>'trace_id'=source_trace.id::text
                    AND receipt.payload->>'self_improvement_proposal_id'=proposal.id::text
             )
             AND EXISTS (
                 SELECT 1 FROM governance_events_stored receipt
                  WHERE receipt.company_id=proposal.company_id AND receipt.origin='system'
                    AND receipt.action='self_improvement_proposal_replayed'
                    AND receipt.subject_type='self_improvement_proposal'
                    AND receipt.subject_id=proposal.id::text
                    AND receipt.payload#>>'{outcome,proposal_id}'=proposal.id::text
                    AND receipt.payload#>>'{outcome,eval_run_id}'=eval.id::text
                    AND receipt.payload#>>'{outcome,eval_pack_id}'=eval.pack_id::text
             )
             AND EXISTS (
                 SELECT 1 FROM governance_events_stored receipt
                  WHERE receipt.company_id=proposal.company_id AND receipt.origin='system'
                    AND receipt.action='self_improvement_quality_ratchet_checked'
                    AND receipt.subject_type='self_improvement_apply'
                    AND receipt.subject_id=apply.id::text
                    AND receipt.payload->>'proposal_id'=proposal.id::text
                    AND receipt.payload->>'ratchet_id'=ratchet.id::text
             )
             AND EXISTS (
                 SELECT 1 FROM governance_events_stored receipt
                  WHERE receipt.company_id=proposal.company_id AND receipt.origin='system'
                    AND receipt.action='self_improvement_effectiveness_checked'
                    AND receipt.subject_type='self_improvement_apply'
                    AND receipt.subject_id=apply.id::text
                    AND receipt.payload->>'proposal_id'=proposal.id::text
                    AND receipt.payload->>'ratchet_id'=ratchet.id::text
             )
             AND EXISTS (
                 SELECT 1 FROM governance_events_stored receipt
                  WHERE receipt.company_id=proposal.company_id AND receipt.origin='system'
                    AND receipt.action='trace_skill_promoted'
                    AND receipt.subject_type='trace_skill_promotion'
                    AND receipt.subject_id=promotion.id::text
                    AND receipt.payload->>'trace_id'=source_trace.id::text
                    AND receipt.payload->>'self_improvement_proposal_id'=proposal.id::text
                    AND receipt.payload->>'skill_id'=skill.id::text
                    AND receipt.payload->>'version'=skill.version
                    AND receipt.payload->>'content_sha256'=skill.content_sha256
             )
           ORDER BY apply.effectiveness_matured_at,proposal.id
           LIMIT $1"#,
    )
    .bind(limit.clamp(1, 100))
    .fetch_all(pool)
    .await?;

    let mut finalized = 0;
    for candidate in candidates {
        let mut tx =
            company_os_core::database::begin_tenant_transaction(pool, candidate.company_id)
                .await
                .map_err(|error| sqlx::Error::Protocol(error.to_string()))?;
        let _: Uuid = sqlx::query_scalar(
            "SELECT company_finalize_observed_si_cycle($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)",
        )
        .bind(candidate.company_id)
        .bind(candidate.source_run_id)
        .bind(candidate.source_trace_id)
        .bind(candidate.failure_event_id)
        .bind(candidate.proposal_id)
        .bind(candidate.eval_run_id)
        .bind(candidate.ratchet_id)
        .bind(candidate.promotion_id)
        .bind(candidate.exposure_run_id)
        .bind(candidate.exposure_trace_id)
        .bind(candidate.outcome_apply_id)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        finalized += 1;
    }
    Ok(finalized)
}
