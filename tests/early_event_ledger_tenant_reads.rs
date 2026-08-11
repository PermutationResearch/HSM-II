//! Raw reads of the early immutable ledgers must be tenant-filtered.
//!
//! Replay/export functions remain the supported read surface, but the roles
//! that execute them still have direct event-table SELECT for the invoker
//! replay functions.  RLS must make that raw capability tenant-bound too.

use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("company")
}

async fn seed_projection_rows(pool: &PgPool, company_id: Uuid) -> (Uuid, Uuid, Uuid) {
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number)
         VALUES($1,'tenant read task','open',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("task");
    let goal_id: Uuid = sqlx::query_scalar(
        "INSERT INTO goals(company_id,title,description,status,sort_order,paperclip_snapshot)
         VALUES($1,'tenant read goal','description','active',1,'{}'::jsonb) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("goal");
    let project_id: Uuid = sqlx::query_scalar(
        "INSERT INTO projects(company_id,title,description,status,sort_order,kind)
         VALUES($1,'tenant read project','description','active',1,'work') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("project");
    (task_id, goal_id, project_id)
}

async fn seed_additional_event_rows(pool: &PgPool, company_id: Uuid) {
    let agent_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO company_agent_events(
             company_id,agent_id,aggregate_version,event_type,from_snapshot,snapshot,actor
         ) VALUES($1,$2,1,'agent_baseline.v1',NULL,$3,'tenant-read-test')",
    )
    .bind(company_id)
    .bind(agent_id)
    .bind(json!({
        "name": "tenant-read-agent",
        "role": "worker",
        "title": null,
        "capabilities": null,
        "reports_to": null,
        "adapter_type": null,
        "adapter_config": {},
        "budget_monthly_cents": null,
        "briefing": null,
        "status": "active",
        "sort_order": 1
    }))
    .execute(pool)
    .await
    .expect("agent event");

    let memory_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO company_memory_entry_events(
             company_id,memory_id,aggregate_version,event_type,from_snapshot,snapshot,actor
         ) VALUES($1,$2,1,'memory_entry_baseline.v1',NULL,$3,'tenant-read-test')",
    )
    .bind(company_id)
    .bind(memory_id)
    .bind(json!({"id": memory_id, "company_id": company_id, "body": "tenant-read"}))
    .execute(pool)
    .await
    .expect("memory entry event");

    let edge_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO company_memory_edge_events(
             company_id,edge_id,aggregate_version,event_type,from_snapshot,snapshot,actor
         ) VALUES($1,$2,1,'memory_edge_baseline.v1',NULL,$3,'tenant-read-test')",
    )
    .bind(company_id)
    .bind(edge_id)
    .bind(json!({"id": edge_id, "company_id": company_id, "relation_type": "related"}))
    .execute(pool)
    .await
    .expect("memory edge event");

    let frame_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO company_workflow_frame_events(
             company_id,frame_id,aggregate_version,event_type,schema_version,
             from_status,to_status,snapshot,actor
         ) VALUES($1,$2,1,'workflow_frame_baseline.v1',1,NULL,'queued',$3,'tenant-read-test')",
    )
    .bind(company_id)
    .bind(frame_id)
    .bind(json!({"id": frame_id, "company_id": company_id, "status": "queued"}))
    .execute(pool)
    .await
    .expect("workflow frame event");
}

const EVENT_TABLES: &[&str] = &[
    "company_task_state_events",
    "company_task_metadata_events",
    "company_goal_events",
    "company_project_events",
    "company_agent_events",
    "company_memory_entry_events",
    "company_memory_edge_events",
    "company_configuration_events",
    "company_workflow_frame_events",
];

async fn visible_count(pool: &mut sqlx::Transaction<'_, sqlx::Postgres>, table: &str) -> i64 {
    let query = format!("SELECT count(*)::BIGINT FROM public.{table}");
    sqlx::query_scalar(&query)
        .fetch_one(&mut **pool)
        .await
        .unwrap_or_else(|error| panic!("visible count for {table}: {error}"))
}

async fn visible_company_count(
    pool: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    table: &str,
    company_id: Uuid,
) -> i64 {
    let query = format!("SELECT count(*)::BIGINT FROM public.{table} WHERE company_id = $1");
    sqlx::query_scalar(&query)
        .bind(company_id)
        .fetch_one(&mut **pool)
        .await
        .unwrap_or_else(|error| panic!("visible tenant count for {table}: {error}"))
}

#[sqlx::test(migrations = "./migrations")]
async fn early_event_tables_are_filtered_by_signed_tenant_context(pool: PgPool) {
    let company_a = seed_company(&pool, &format!("early-read-a-{}", Uuid::new_v4())).await;
    let company_b = seed_company(&pool, &format!("early-read-b-{}", Uuid::new_v4())).await;
    seed_projection_rows(&pool, company_a).await;
    seed_projection_rows(&pool, company_b).await;
    seed_additional_event_rows(&pool, company_a).await;
    seed_additional_event_rows(&pool, company_b).await;

    for role in ["hsm_company_readonly", "hsm_company_runtime"] {
        assert_role_tenant_boundary(&pool, role, company_a, company_b).await;
    }
}

async fn assert_role_tenant_boundary(pool: &PgPool, role: &str, company_a: Uuid, company_b: Uuid) {
    let mut tx = pool.begin().await.expect("readonly transaction");
    sqlx::query(&format!("SET LOCAL SESSION AUTHORIZATION '{role}'"))
        .execute(&mut *tx)
        .await
        .unwrap_or_else(|error| panic!("{role} role: {error}"));
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_a)
        .execute(&mut *tx)
        .await
        .unwrap_or_else(|error| panic!("{role} signed tenant context: {error}"));

    for table in EVENT_TABLES {
        assert_eq!(
            visible_count(&mut tx, table).await,
            1,
            "{role} tenant A/{table}"
        );
        assert_eq!(
            visible_company_count(&mut tx, table, company_a).await,
            1,
            "{role} tenant A owns its {table} row"
        );
        assert_eq!(
            visible_company_count(&mut tx, table, company_b).await,
            0,
            "{role} tenant A cannot read tenant B {table} rows"
        );
    }
    tx.rollback()
        .await
        .unwrap_or_else(|error| panic!("{role} rollback: {error}"));

    let mut no_context = pool.begin().await.expect("no-context transaction");
    sqlx::query(&format!("SET LOCAL SESSION AUTHORIZATION '{role}'"))
        .execute(&mut *no_context)
        .await
        .unwrap_or_else(|error| panic!("{role} without context: {error}"));
    for table in EVENT_TABLES {
        assert_eq!(
            visible_count(&mut no_context, table).await,
            0,
            "{role} missing tenant context must fail closed for {table}"
        );
    }
    no_context
        .rollback()
        .await
        .unwrap_or_else(|error| panic!("{role} no-context rollback: {error}"));
}
