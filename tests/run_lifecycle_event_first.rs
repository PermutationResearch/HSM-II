//! The run lifecycle baseline is appended before the operational projection.

use sqlx::PgPool;
use uuid::Uuid;

#[sqlx::test(migrations = "./migrations")]
async fn run_lifecycle_baseline_trigger_is_before_insert(pool: PgPool) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(format!("run-event-first-{}", Uuid::new_v4()))
            .fetch_one(&pool)
            .await
            .expect("company");
    let timing: String = sqlx::query_scalar(
        "SELECT CASE WHEN (trigger_info.tgtype & 2) = 2 THEN 'before' ELSE 'after' END
           FROM pg_trigger AS trigger_info
          WHERE trigger_info.tgrelid = 'public.agent_runs_stored'::regclass
            AND trigger_info.tgname = 'agent_runs_lifecycle_baseline_before_insert'
            AND NOT trigger_info.tgisinternal",
    )
    .fetch_one(&pool)
    .await
    .expect("run baseline trigger catalog row");
    assert_eq!(timing, "before");

    let run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs_stored(company_id,external_system,status)
         VALUES($1,'hsm','running') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("run projection");
    let baseline: (i64, String) = sqlx::query_as(
        "SELECT aggregate_version,event_type
           FROM company_run_lifecycle_events
          WHERE company_id=$1 AND run_id=$2",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("run baseline event");
    assert_eq!(baseline, (1, "run_baseline.v1".to_string()));
}
