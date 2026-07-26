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
    let mut tx = pool.begin().await?;
    let Some(requested_agent) = sqlx::query_scalar::<_, Option<String>>(
        r#"SELECT COALESCE(
                 NULLIF(btrim(checked_out_by),''),
                 NULLIF(btrim(owner_persona),'')
               )
           FROM tasks
           WHERE id=$1 AND company_id=$2
           FOR UPDATE"#,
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

    let task = sqlx::query_as::<_, ExecuteTaskRow>(
        r#"SELECT title,specification,checked_out_by,owner_persona,
                  company_id,goal_ancestry,context_notes,capability_refs,
                  primary_goal_id,parent_task_id
           FROM tasks
           WHERE id=$1 AND company_id=$2
           FOR UPDATE"#,
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await?;

    let sql = format!(
        r#"WITH claimed AS (
               UPDATE tasks AS t SET state='in_progress', updated_at=now()
               WHERE t.id=$1 AND t.company_id=$2 AND t.state='open'
                 AND t.requires_human=false
                 AND {dependency_gate}
                 AND NOT EXISTS (
                     SELECT 1 FROM agent_runs running
                     WHERE running.company_id=t.company_id
                       AND running.task_id=t.id
                       AND running.status='running'
                 )
               RETURNING id, company_id
           ), created_run AS (
               INSERT INTO agent_runs(company_id, task_id, external_system, status)
               SELECT company_id, id, 'hsm_auto', 'running' FROM claimed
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
        .fetch_optional(&mut *tx)
        .await?;
    let Some(run_id) = run_id else {
        tx.commit().await?;
        return Ok(None);
    };
    tx.commit().await?;
    Ok(Some(AutoDispatchClaim {
        run_id,
        actor: requested_agent,
        task,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn seed_scheduler_task(pool: &PgPool, slug: &str) -> (Uuid, Uuid) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company");
        let task_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO tasks(company_id,title,state,owner_persona,display_number,updated_at)
               VALUES($1,'Scheduler task','open','operator',1,now()-interval '1 minute')
               RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("seed task");
        (company_id, task_id)
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn external_claim_must_settle_before_auto_dispatch_mutates(pool: PgPool) {
        let (company_id, task_id) =
            seed_scheduler_task(&pool, "dispatch-external-claim-gate").await;
        let bead_id = "hsm-dispatch-external-claim-gate";
        sqlx::query(
            r#"INSERT INTO bead_task_correlations(
                   company_id,bead_id,task_id,phase,provenance,created_by
               ) VALUES($1,$2,$3,'linked','test','test')"#,
        )
        .bind(company_id)
        .bind(bead_id)
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("link task to bead");

        let unsettled = claim_auto_dispatch(&pool, task_id, company_id)
            .await
            .expect("unsettled claim query");
        assert!(unsettled.is_none());
        let (state, runs, receipts): (String, i64, i64) = sqlx::query_as(
            r#"SELECT t.state,
                      (SELECT count(*) FROM agent_runs r WHERE r.task_id=t.id),
                      (SELECT count(*) FROM governance_events e
                       WHERE e.company_id=t.company_id
                         AND e.subject_id=t.id::text
                         AND e.action='task_auto_dispatched')
               FROM tasks t WHERE t.id=$1 AND t.company_id=$2"#,
        )
        .bind(task_id)
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("load refused claim effects");
        assert_eq!(state, "open");
        assert_eq!(runs, 0, "refusal must not create an agent run");
        assert_eq!(receipts, 0, "refusal must not create a dispatch receipt");

        let receipt_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO governance_events(
                   company_id,actor,action,subject_type,subject_id,payload,severity,origin
               ) VALUES($1,'test','authored_bead_outbox_prepared','bead',$2,'{}','info','system')
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(bead_id)
        .fetch_one(&pool)
        .await
        .expect("seed claim receipt");
        let operation_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_bead_outbox_operations(
                   company_id,bead_id,task_id,operation,idempotency_key,request_hash,
                   status,receipt_id,created_by,external_observation
               ) VALUES(
                   $1,$2,$3,'claim',$4,'test-request-hash','applied',$5,'test',
                   jsonb_build_object(
                       'schema','company_os.bead_outbox_observation.v1',
                       'classification','applied','external_status','in_progress'
                   )
               ) RETURNING id"#,
        )
        .bind(company_id)
        .bind(bead_id)
        .bind(task_id)
        .bind(format!("test-claim-{}", Uuid::new_v4()))
        .bind(receipt_id)
        .fetch_one(&pool)
        .await
        .expect("seed applied claim");
        sqlx::query(
            "INSERT INTO company_bead_outbox_events(operation_id,sequence,kind) VALUES($1,0,'applied')",
        )
        .bind(operation_id)
        .execute(&pool)
        .await
        .expect("seed applied claim event");

        let admitted = claim_auto_dispatch(&pool, task_id, company_id)
            .await
            .expect("settled claim query");
        assert!(admitted.is_some(), "settled claim must admit dispatch");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn claim_returns_snapshot_written_before_it_acquired_the_task_lock(pool: PgPool) {
        let (company_id, task_id) = seed_scheduler_task(&pool, "dispatch-locked-snapshot").await;
        let mut writer = pool.begin().await.expect("begin concurrent writer");
        sqlx::query("SELECT id FROM tasks WHERE id=$1 AND company_id=$2 FOR UPDATE")
            .bind(task_id)
            .bind(company_id)
            .execute(&mut *writer)
            .await
            .expect("lock task before claim");
        sqlx::query(
            "UPDATE tasks SET title='Locked snapshot',owner_persona='locked-agent' WHERE id=$1 AND company_id=$2",
        )
        .bind(task_id)
        .bind(company_id)
        .execute(&mut *writer)
        .await
        .expect("stage authoritative assignment update");

        let claim_pool = pool.clone();
        let claim_handle =
            tokio::spawn(
                async move { claim_auto_dispatch(&claim_pool, task_id, company_id).await },
            );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(
            !claim_handle.is_finished(),
            "claim must wait for the authoritative task writer"
        );
        writer.commit().await.expect("commit authoritative update");

        let claim = claim_handle
            .await
            .expect("join claim")
            .expect("claim query")
            .expect("admitted claim");
        assert_eq!(claim.actor, "locked-agent");
        assert_eq!(claim.task.title, "Locked snapshot");
        assert_eq!(claim.task.owner_persona.as_deref(), Some("locked-agent"));
    }
}
