//! Resolve the world-tool ceiling from authoritative task provenance, never run input.
use super::*;

pub(super) async fn enabled_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    task_id: Option<Uuid>,
) -> Result<bool, sqlx::Error> {
    let Some(task_id) = task_id else {
        return Ok(false);
    };
    #[cfg(feature = "living-world")]
    {
        // World producer records are authoritative provenance. Flat intake
        // normalizes display sources and adds inert label/ticket references.
        let trusted: bool = sqlx::query_scalar(
            r#"SELECT EXISTS(SELECT 1 FROM tasks t WHERE t.company_id=$1 AND t.id=$2
              AND EXISTS(SELECT 1 FROM governance_events g WHERE g.company_id=t.company_id AND g.action='task_created' AND g.subject_type='task' AND g.subject_id=t.id::text)
              AND (
                EXISTS(SELECT 1 FROM company_world_events e WHERE e.company_id=t.company_id AND e.kind='requested' AND e.payload->>'task_id'=t.id::text)
                OR EXISTS(SELECT 1 FROM company_world_repair_episodes e JOIN company_world_repair_publications p ON p.company_id=e.company_id AND p.episode_id=e.id WHERE e.company_id=t.company_id AND e.task_id=t.id AND p.status='observed' AND company_world_repair_policy_current(e.company_id,e.id))
              )
              AND (SELECT count(*) FROM jsonb_array_elements(t.capability_refs) r WHERE r->>'kind'='tool')=5
              AND (SELECT count(DISTINCT r->>'ref') FROM jsonb_array_elements(t.capability_refs) r WHERE r->>'kind'='tool')=5
              AND NOT EXISTS(SELECT 1 FROM jsonb_array_elements(t.capability_refs) r
                WHERE (r->>'kind' IS DISTINCT FROM 'tool' AND r->>'kind' IS DISTINCT FROM 'label' AND r->>'kind' IS DISTINCT FROM 'ticket')
                  OR (r->>'kind'='tool' AND (r->>'ref' IS NULL OR r->>'ref' NOT IN ('company_world_inspect','company_world_history','company_world_propose','company_world_repair','company_world_call'))))
              AND (t.step_policy->'guardrails'->'tool_policy') @> '{"company_world_inspect":"allow","company_world_history":"allow","company_world_propose":"allow","company_world_repair":"allow","company_world_call":"allow"}'::jsonb)"#
        ).bind(company_id).bind(task_id).fetch_one(&mut **tx).await?;
        Ok(trusted)
    }
    #[cfg(not(feature = "living-world"))]
    {
        let _ = (tx, company_id, task_id);
        Ok(false)
    }
}
