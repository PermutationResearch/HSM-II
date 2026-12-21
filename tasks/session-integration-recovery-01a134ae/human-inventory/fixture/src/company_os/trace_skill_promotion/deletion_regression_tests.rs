use super::*;

async fn seed_verified_rerun(pool: &sqlx::PgPool, slug: &str) -> (Uuid, Uuid, Uuid) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .expect("seed company");
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'verified rerun',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("seed rerun task");
    let run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,external_system,status,finished_at) VALUES($1,$2,'test','success',now()) RETURNING id",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(pool)
    .await
    .expect("seed rerun");
    let source_trace_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_run_traces(company_id,actor,prompt_hash,outcome) VALUES($1,'test','source','error') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("seed source trace");
    let rerun_trace_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_run_traces(
               company_id,run_id,task_id,actor,prompt_hash,outcome
           ) VALUES($1,$2,$3,'test','rerun','success') RETURNING id"#,
    )
    .bind(company_id)
    .bind(run_id)
    .bind(task_id)
    .fetch_one(pool)
    .await
    .expect("seed rerun trace");
    let promotion_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO trace_skill_promotions(
               company_id,trace_id,proposed_skill_slug,source_outcome,
               re_run_task_id,re_run_expected_run_id,re_run_trace_id,
               re_run_outcome,re_run_at
           ) VALUES($1,$2,'verified-delete-regression','error',$3,$4,$5,'success',now())
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(source_trace_id)
    .bind(task_id)
    .bind(run_id)
    .bind(rerun_trace_id)
    .fetch_one(pool)
    .await
    .expect("seed exact verified rerun");
    (company_id, task_id, promotion_id)
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn deleting_verified_rerun_task_retires_exact_success_evidence(pool: sqlx::PgPool) {
    let (company_id, task_id, promotion_id) =
        seed_verified_rerun(&pool, "trace-rerun-task-delete").await;

    sqlx::query("DELETE FROM tasks WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("supported task deletion remains valid");

    let retired: (Option<Uuid>, Option<Uuid>, Option<Uuid>, Option<String>) = sqlx::query_as(
        r#"SELECT re_run_task_id,re_run_expected_run_id,re_run_trace_id,re_run_outcome
           FROM trace_skill_promotions WHERE company_id=$1 AND id=$2"#,
    )
    .bind(company_id)
    .bind(promotion_id)
    .fetch_one(&pool)
    .await
    .expect("load retired verification tuple");
    assert_eq!(retired, (None, None, None, None));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn company_cascade_accepts_an_exact_verified_rerun(pool: sqlx::PgPool) {
    let (company_id, _, _) = seed_verified_rerun(&pool, "trace-rerun-company-delete").await;

    sqlx::query("DELETE FROM companies WHERE id=$1")
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("company cascade with verified rerun");
    let remaining: i64 =
        sqlx::query_scalar("SELECT count(*) FROM trace_skill_promotions WHERE company_id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("count cascaded promotions");
    assert_eq!(remaining, 0);
}
