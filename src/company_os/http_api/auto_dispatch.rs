use sqlx::PgPool;
use uuid::Uuid;

use crate::company_os::http_worker::ExecuteTaskRow;

pub(super) struct AutoDispatchClaim {
    pub(super) run_id: Uuid,
    pub(super) actor: String,
    pub(super) task: ExecuteTaskRow,
}

/// Atomically claim one scheduler task and return the exact execution snapshot
/// observed under the admission lock. Callers must build model context only
/// from this result, never from the earlier advisory eligibility scan.
pub(super) async fn claim_auto_dispatch(
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
) -> Result<Option<AutoDispatchClaim>, sqlx::Error> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    if !crate::company_os::task_admission::lock_task_admission_scope_tx(
        &mut tx, company_id, task_id,
    )
    .await?
    {
        return Ok(None);
    }
    let Some(requested_agent) = sqlx::query_scalar::<_, Option<String>>(
        r#"SELECT COALESCE(
                 NULLIF(btrim(checked_out_by),''),
                 NULLIF(btrim(owner_persona),'')
               )
           FROM tasks
           WHERE id=$1 AND company_id=$2"#,
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await?
    .flatten() else {
        return Ok(None);
    };
    if crate::company_os::task_admission::check_checkout_admission_tx(
        &mut tx,
        company_id,
        task_id,
        &requested_agent,
    )
    .await?
    .is_err()
    {
        return Ok(None);
    }

    if super::super::company_capacity::lock_company_capacity_tx(&mut tx, company_id, task_id)
        .await?
        .is_some_and(|capacity| !capacity.available())
    {
        tx.commit().await?;
        return Ok(None);
    }

    let task = sqlx::query_as::<_, ExecuteTaskRow>(
        r#"SELECT title,specification,checked_out_by,owner_persona,
                  company_id,goal_ancestry,context_notes,capability_refs,
                  primary_goal_id,parent_task_id,requires_human
           FROM tasks
           WHERE id=$1 AND company_id=$2
           FOR UPDATE"#,
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await?;

    let unresolved =
        crate::company_os::capability_integrity::unresolved_required_capability_refs_tx(
            &mut tx,
            company_id,
            &task.capability_refs,
        )
        .await?;
    if task.requires_human || !unresolved.is_empty() {
        let reason = if task.requires_human {
            "human_approval_required"
        } else {
            "required_capability_unresolved"
        };
        let unresolved = unresolved
            .into_iter()
            .map(|capability| {
                serde_json::json!({
                    "kind": capability.kind,
                    "ref": capability.reference,
                })
            })
            .collect::<Vec<_>>();
        sqlx::query(
            r#"INSERT INTO governance_events
               (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
               VALUES($1,$2,'task_auto_dispatch_refused','task',$3,$4,'warning','system')"#,
        )
        .bind(company_id)
        .bind(&requested_agent)
        .bind(task_id.to_string())
        .bind(sqlx::types::Json(serde_json::json!({
            "reason": reason,
            "unresolved_required_capabilities": unresolved,
        })))
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        return Ok(None);
    }

    let sql = format!(
        r#"WITH claimed AS (
               UPDATE tasks AS t SET state='in_progress', updated_at=now()
               WHERE t.id=$1 AND t.company_id=$2 AND t.state='open'
                 AND t.requires_human=false
                 AND NOT t.capability_refs @>
                     '[{{"kind":"replanner","ref":"replan_proposal"}}]'::jsonb
                 AND {dependency_gate}
                 AND NOT EXISTS (
                     SELECT 1 FROM agent_runs running
                     WHERE running.company_id=t.company_id
                       AND running.task_id=t.id
                       AND running.status='running'
                 )
               RETURNING id, company_id
           ), created_run AS (
               INSERT INTO agent_runs(company_id, task_id, external_system, status, meta)
               SELECT company_id, id, 'hsm_auto', 'running',
                      jsonb_build_object(
                          'runtime_composition_schema', $4::text,
                          'runtime_composition_digest', $5::text
                      )
               FROM claimed
               RETURNING id, company_id, task_id
           )
           INSERT INTO governance_events
               (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           SELECT company_id, $3, 'task_auto_dispatched', 'task', task_id::text,
                  jsonb_build_object('source','auto_dispatch','run_id',id), 'info', 'system'
           FROM created_run
           RETURNING (payload->>'run_id')::uuid"#,
        dependency_gate = crate::company_os::task_admission::FRONTIER_DEPENDENCY_GATE_SQL,
    );
    let run_id = sqlx::query_scalar(&sql)
        .bind(task_id)
        .bind(company_id)
        .bind(&requested_agent)
        .bind(crate::company_os::runtime_composition::SCHEMA)
        .bind(crate::company_os::runtime_composition::current().digest)
        .fetch_optional(&mut *tx)
        .await?;
    let Some(run_id) = run_id else {
        tx.commit().await?;
        return Ok(None);
    };
    super::super::effective_guardrails::resolve_and_seal_existing_run_tx(
        &mut tx,
        company_id,
        run_id,
        Some(task_id),
        None,
    )
    .await?;
    super::super::flywheel_outcome_lineage::bind_authoritative_run_tx(
        &mut tx, company_id, task_id, run_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Some(AutoDispatchClaim {
        run_id,
        actor: requested_agent,
        task,
    }))
}

#[cfg(test)]
#[path = "auto_dispatch/tests.rs"]
mod tests;
