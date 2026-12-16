use super::{task_db_err, ApiError, TaskRow};
use crate::company_os::{agent_chat_skill_routing, coaching_context};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

// Scope the evidence before ranking. A later correction counts even after an
// independent evaluation has passed. Unknown cost is never treated as zero.
const HISTORY: &str = include_str!("omp_history.sql");

async fn history(pool: &PgPool, company: Uuid, task: Uuid) -> Result<Value, sqlx::Error> {
    // Receipt RLS and the chain verifier both require a transaction-bound tenant.
    let mut tx =
        company_os_core::database::begin_read_only_tenant_transaction(pool, company).await?;
    let rows = sqlx::query_scalar(HISTORY)
        .bind(company)
        .bind(task)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(rows)
}

pub(super) async fn advice(pool: &PgPool, task: &TaskRow) -> Result<Value, ApiError> {
    let history = history(pool, task.company_id, task.id)
        .await
        .map_err(task_db_err)?;
    let coaching = coaching_context::promoted_feedback(pool, task.company_id, task.id)
        .await
        .map_err(task_db_err)?;
    let routing = agent_chat_skill_routing::prepare(
        pool,
        task.company_id,
        &task.title,
        &[],
        None,
        Vec::new(),
    )
    .await;
    let skill = routing.prompt_markdown();
    let details = routing.response_json();
    Ok(json!({
        "schema": "company_os.omp_task_advice.v1",
        "company_id": task.company_id,
        "task_id": task.id,
        "history": history,
        "coaching": coaching,
        "guidance": skill,
        "skills": details["loadedSkills"],
    }))
}

#[cfg(test)]
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn runtime_history_requires_the_current_settled_run(pool: PgPool) -> Result<(), sqlx::Error> {
    use crate::company_os::task_state::{apply_change_tx, transition_tx, TaskChange, TaskState};
    let company: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('omp-history','OMP history') RETURNING id",
    )
    .fetch_one(&pool)
    .await?;
    let task: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number)
         VALUES($1,'Invoice','in_progress',1) RETURNING id",
    )
    .bind(company)
    .fetch_one(&pool)
    .await?;
    sqlx::query(
        "INSERT INTO company_eval_packs(company_id,label,persona,prompt,scorer)
         VALUES($1,'invoice','reviewer','Check invoice','task_state')",
    )
    .bind(company)
    .execute(&pool)
    .await?;

    // Both runs finished and passed an independent evaluation. Only the
    // second run was authorized to settle this task.
    for settled in [false, true] {
        let run: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,status,finished_at,external_system,external_run_id,meta)
             VALUES($1,$2,$3,$4,'zeron-desktop',$5,$6) RETURNING id",
        )
        .bind(company)
        .bind(task)
        .bind(if settled { "settlement_pending" } else { "success" })
        .bind((!settled).then(chrono::Utc::now))
        .bind(format!("zeron-desktop:{settled}"))
        .bind(json!({"provider": "omp", "model": "candidate"}))
        .fetch_one(&pool)
        .await?;
        sqlx::query(
            "INSERT INTO run_execution_events(company_id,run_id,task_id,event_seq,event_type,effective_model)
             VALUES($1,$2,$3,1,'runtime_turn_completed','candidate')",
        )
        .bind(company)
        .bind(run)
        .bind(task)
        .execute(&pool)
        .await?;
        if settled {
            let mut tx = pool.begin().await?;
            apply_change_tx(
                &mut tx,
                task,
                company,
                TaskChange::StageVerification(run),
                "owner",
                "Review invoice",
            )
            .await
            .unwrap()
            .expect("stage invoice");
            transition_tx(
                &mut tx,
                task,
                company,
                Some(TaskState::ClosePending),
                TaskState::Done,
                "owner",
                "Verified invoice",
            )
            .await
            .unwrap();
            tx.commit().await?;
        }
        let eval: Uuid = sqlx::query_scalar(
            "INSERT INTO company_eval_runs(company_id,candidate,scorer_version,n_tasks,mean_score,
                    pass_threshold,passed,summary,finished_at,dataset_content_hash)
             VALUES($1,'candidate','fixture-v1',1,1,0.8,true,$2,now(),company_eval_dataset_content_hash($1))
             RETURNING id",
        )
        .bind(company)
        .bind(json!({
            "subject": {"kind": "agent_run", "run_id": run},
            "task_label": "invoice",
            "scorer": "task_state",
            "evaluation_kind": "business_quality"
        }))
        .fetch_one(&pool)
        .await?;
        sqlx::query(
            "INSERT INTO company_run_quality_verdicts(company_id,run_id,eval_run_id,verdict_state,
                 evaluator,evaluated_at,expires_at,scorer_version,dataset_content_hash,evidence_refs,
                 governance,idempotency_key)
             SELECT company_id,$1,id,'pass','reviewer',finished_at,finished_at+interval '1 hour',
                    scorer_version,dataset_content_hash,$3,'{}','review' FROM company_eval_runs WHERE id=$2"
        )
        .bind(run)
        .bind(eval)
        .bind(json!([{"kind": "company_eval_run", "id": eval}]))
        .execute(&pool)
        .await?;
    }
    let runtime = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .after_connect(|connection, _| {
            Box::pin(async move {
                sqlx::query("SET ROLE hsm_company_runtime")
                    .execute(connection)
                    .await?;
                Ok(())
            })
        })
        .connect_with(pool.connect_options().as_ref().clone())
        .await?;
    let rows = history(&runtime, company, task).await?;
    runtime.close().await;
    assert_eq!(rows[0]["wins"], 1, "{rows}");
    assert_eq!(rows[0]["failures"], 0, "{rows}");
    Ok(())
}
