use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::company_os::http_worker::ExecuteTaskRow;

pub(super) struct AutoDispatchClaim {
    pub(super) run_id: Uuid,
    pub(super) actor: String,
    pub(super) task: ExecuteTaskRow,
}

/// Actor recorded on refusals observed before a checkout identity resolves.
const SCHEDULER_ACTOR: &str = "auto-dispatch-scheduler";

/// Terminally refuse this claim attempt, receipting the reason into
/// `governance_events` (hsm-refusal-receipts-g3ki: no silent zeros). The
/// receipt is evidence, never control flow — a failed write is logged and the
/// refusal still stands, so this consumes the transaction and cannot error.
async fn refuse(
    mut tx: Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    actor: &str,
    reason: &str,
    detail: serde_json::Value,
) -> Option<AutoDispatchClaim> {
    // Detail fields stay top-level in the payload — established by the
    // pre-existing capability-refusal event shape that tests and dashboards
    // already read.
    let mut payload = match detail {
        serde_json::Value::Object(map) => map,
        other => serde_json::Map::from_iter([("detail".to_string(), other)]),
    };
    payload.insert("reason".to_string(), serde_json::json!(reason));
    payload.insert("source".to_string(), serde_json::json!("auto_dispatch"));
    let write = sqlx::query(
        r#"INSERT INTO governance_events
           (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
           VALUES($1,$2,'task_auto_dispatch_refused','task',$3,$4,'warning','system')"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(task_id.to_string())
    .bind(sqlx::types::Json(serde_json::Value::Object(payload)))
    .execute(&mut *tx)
    .await;
    match write {
        Ok(_) => {
            if let Err(error) = tx.commit().await {
                tracing::warn!(%task_id, reason, %error, "auto-dispatch refusal receipt commit failed");
            }
        }
        Err(error) => {
            tracing::warn!(%task_id, reason, %error, "auto-dispatch refusal receipt write failed");
            let _ = tx.rollback().await;
        }
    }
    None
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
        return Ok(refuse(
            tx,
            company_id,
            task_id,
            SCHEDULER_ACTOR,
            "admission_scope_lock_unavailable",
            serde_json::json!({}),
        )
        .await);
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
        return Ok(refuse(
            tx,
            company_id,
            task_id,
            SCHEDULER_ACTOR,
            "checkout_identity_missing",
            serde_json::json!({}),
        )
        .await);
    };
    if let Err(refusal) = crate::company_os::task_admission::check_checkout_admission_tx(
        &mut tx,
        company_id,
        task_id,
        &requested_agent,
    )
    .await?
    {
        return Ok(refuse(
            tx,
            company_id,
            task_id,
            &requested_agent,
            refusal.code(),
            serde_json::json!({"admission": format!("{refusal:?}")}),
        )
        .await);
    }

    if let Some(reason) = super::super::company_capacity::admission_refusal(
        super::super::company_capacity::lock_company_capacity_tx(&mut tx, company_id, task_id)
            .await?,
    ) {
        return Ok(refuse(
            tx,
            company_id,
            task_id,
            &requested_agent,
            reason,
            serde_json::json!({}),
        )
        .await);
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
        return Ok(refuse(
            tx,
            company_id,
            task_id,
            &requested_agent,
            reason,
            serde_json::json!({"unresolved_required_capabilities": unresolved}),
        )
        .await);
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
        // The atomic claim gate conflates four distinct refusals into "no
        // row"; re-read the gate inputs so the receipt carries which one
        // actually held. Best-effort: a failed read falls back to the
        // undifferentiated code rather than blocking the refusal.
        let diagnose = format!(
            r#"SELECT t.state <> 'open',
                      t.capability_refs @>
                          '[{{"kind":"replanner","ref":"replan_proposal"}}]'::jsonb,
                      EXISTS (
                          SELECT 1 FROM agent_runs running
                          WHERE running.company_id=t.company_id
                            AND running.task_id=t.id
                            AND running.status='running'
                      ),
                      NOT ({dependency_gate})
               FROM tasks t WHERE t.id=$1 AND t.company_id=$2"#,
            dependency_gate = crate::company_os::task_admission::FRONTIER_DEPENDENCY_GATE_SQL,
        );
        let observed: Option<(bool, bool, bool, bool)> = sqlx::query_as(&diagnose)
            .bind(task_id)
            .bind(company_id)
            .fetch_optional(&mut *tx)
            .await
            .unwrap_or(None);
        let reason = match observed {
            Some((true, _, _, _)) => "task_state_not_open",
            Some((_, true, _, _)) => "replan_proposal_flagged",
            Some((_, _, true, _)) => "concurrent_run_active",
            Some((_, _, _, true)) => "dependency_gate_unsatisfied",
            // The gate inputs all look satisfiable now: another claimer won
            // the race between our read and the UPDATE, or the read failed.
            _ => "claim_not_admitted",
        };
        return Ok(refuse(
            tx,
            company_id,
            task_id,
            &requested_agent,
            reason,
            serde_json::json!({}),
        )
        .await);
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
