//! v2 snapshot identity contract for the early immutable aggregates.

use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool};
use uuid::Uuid;

async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company")
}

fn database_code(error: &sqlx::Error) -> Option<String> {
    error
        .as_database_error()
        .and_then(|database| database.code())
        .map(|code| code.into_owned())
}

#[sqlx::test(migrations = "./migrations")]
async fn new_task_goal_project_events_embed_identity_and_replay_normalizes_it(pool: PgPool) {
    let company_id = seed_company(&pool, "snapshot-identity-v2").await;
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'task',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("create task");
    let goal_id: Uuid =
        sqlx::query_scalar("INSERT INTO goals(company_id,title) VALUES($1,'goal') RETURNING id")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("create goal");
    let project_id: Uuid = sqlx::query_scalar(
        "INSERT INTO projects(company_id,title) VALUES($1,'project') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("create project");

    let task_snapshot: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT metadata FROM company_task_metadata_events WHERE company_id=$1 AND task_id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("load task v2 snapshot");
    assert_eq!(task_snapshot.0["company_id"], company_id.to_string());
    assert_eq!(task_snapshot.0["task_id"], task_id.to_string());

    let goal_snapshot: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT snapshot FROM company_goal_events WHERE company_id=$1 AND goal_id=$2",
    )
    .bind(company_id)
    .bind(goal_id)
    .fetch_one(&pool)
    .await
    .expect("load goal v2 snapshot");
    assert_eq!(goal_snapshot.0["company_id"], company_id.to_string());
    assert_eq!(goal_snapshot.0["goal_id"], goal_id.to_string());

    let project_snapshot: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT snapshot FROM company_project_events WHERE company_id=$1 AND project_id=$2",
    )
    .bind(company_id)
    .bind(project_id)
    .fetch_one(&pool)
    .await
    .expect("load project v2 snapshot");
    assert_eq!(project_snapshot.0["company_id"], company_id.to_string());
    assert_eq!(project_snapshot.0["project_id"], project_id.to_string());

    let replayed_task: SqlxJson<Value> =
        sqlx::query_scalar("SELECT metadata FROM company_replay_task_metadata($1,$2)")
            .bind(company_id)
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .expect("replay task metadata");
    assert_eq!(replayed_task.0["title"], "task");
    assert!(replayed_task.0.get("company_id").is_none());
    assert!(replayed_task.0.get("task_id").is_none());

    let replayed_goal: SqlxJson<Value> =
        sqlx::query_scalar("SELECT snapshot FROM company_replay_goal($1,$2)")
            .bind(company_id)
            .bind(goal_id)
            .fetch_one(&pool)
            .await
            .expect("replay goal");
    assert_eq!(replayed_goal.0["title"], "goal");
    assert!(replayed_goal.0.get("company_id").is_none());
    assert!(replayed_goal.0.get("goal_id").is_none());

    let replayed_project: SqlxJson<Value> =
        sqlx::query_scalar("SELECT snapshot FROM company_replay_project($1,$2)")
            .bind(company_id)
            .bind(project_id)
            .fetch_one(&pool)
            .await
            .expect("replay project");
    assert_eq!(replayed_project.0["title"], "project");
    assert!(replayed_project.0.get("company_id").is_none());
    assert!(replayed_project.0.get("project_id").is_none());
}

#[sqlx::test(migrations = "./migrations")]
async fn v2_event_rows_reject_embedded_identity_mismatch(pool: PgPool) {
    let company_id = seed_company(&pool, "snapshot-identity-constraint").await;
    let other_company = seed_company(&pool, "snapshot-identity-constraint-other").await;
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'task',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("create task");
    let goal_id: Uuid =
        sqlx::query_scalar("INSERT INTO goals(company_id,title) VALUES($1,'goal') RETURNING id")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("create goal");
    let project_id: Uuid = sqlx::query_scalar(
        "INSERT INTO projects(company_id,title) VALUES($1,'project') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("create project");

    let task_snapshot: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT metadata FROM company_task_metadata_events WHERE company_id=$1 AND task_id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("load task baseline");
    let mut forged_task = task_snapshot.0.clone();
    forged_task["company_id"] = json!(other_company);
    let task_error = sqlx::query(
        "INSERT INTO company_task_metadata_events(
             company_id,task_id,aggregate_version,event_type,schema_version,
             from_metadata,metadata,actor
         ) VALUES($1,$2,2,'task_metadata_changed.v2',2,$3,$4,'constraint-test')",
    )
    .bind(company_id)
    .bind(task_id)
    .bind(task_snapshot)
    .bind(SqlxJson(forged_task))
    .execute(&pool)
    .await
    .expect_err("task v2 identity constraint must reject a forged snapshot");
    assert_eq!(database_code(&task_error).as_deref(), Some("23514"));

    let goal_snapshot: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT snapshot FROM company_goal_events WHERE company_id=$1 AND goal_id=$2",
    )
    .bind(company_id)
    .bind(goal_id)
    .fetch_one(&pool)
    .await
    .expect("load goal baseline");
    let mut forged_goal = goal_snapshot.0.clone();
    forged_goal["company_id"] = json!(other_company);
    let goal_error = sqlx::query(
        "INSERT INTO company_goal_events(
             company_id,goal_id,aggregate_version,event_type,schema_version,
             from_snapshot,snapshot,actor
         ) VALUES($1,$2,2,'goal_changed.v2',2,$3,$4,'constraint-test')",
    )
    .bind(company_id)
    .bind(goal_id)
    .bind(goal_snapshot)
    .bind(SqlxJson(forged_goal))
    .execute(&pool)
    .await
    .expect_err("goal v2 identity constraint must reject a forged snapshot");
    assert_eq!(database_code(&goal_error).as_deref(), Some("23514"));

    let project_snapshot: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT snapshot FROM company_project_events WHERE company_id=$1 AND project_id=$2",
    )
    .bind(company_id)
    .bind(project_id)
    .fetch_one(&pool)
    .await
    .expect("load project baseline");
    let mut forged_project = project_snapshot.0.clone();
    forged_project["company_id"] = json!(other_company);
    let project_error = sqlx::query(
        "INSERT INTO company_project_events(
             company_id,project_id,aggregate_version,event_type,schema_version,
             from_snapshot,snapshot,actor
         ) VALUES($1,$2,2,'project_changed.v2',2,$3,$4,'constraint-test')",
    )
    .bind(company_id)
    .bind(project_id)
    .bind(project_snapshot)
    .bind(SqlxJson(forged_project))
    .execute(&pool)
    .await
    .expect_err("project v2 identity constraint must reject a forged snapshot");
    assert_eq!(database_code(&project_error).as_deref(), Some("23514"));
}

#[sqlx::test(migrations = "./migrations")]
async fn v2_upcasters_reject_forged_cross_aggregate_snapshot_identity(pool: PgPool) {
    let company_id = seed_company(&pool, "snapshot-identity-forged").await;
    let other_company = seed_company(&pool, "snapshot-identity-other").await;
    let task_id = Uuid::new_v4();
    let goal_id = Uuid::new_v4();
    let project_id = Uuid::new_v4();

    for (aggregate_kind, event_type, aggregate_key, aggregate_id, field) in [
        (
            "task_metadata",
            "task_metadata_changed.v2",
            "task_id",
            task_id,
            "metadata",
        ),
        ("goal", "goal_changed.v2", "goal_id", goal_id, "snapshot"),
        (
            "project",
            "project_changed.v2",
            "project_id",
            project_id,
            "snapshot",
        ),
    ] {
        let mut event = json!({
            "event_type": event_type,
            "schema_version": 2,
            "company_id": company_id,
            "from_metadata": null,
            "from_snapshot": null
        });
        event[aggregate_key] = json!(aggregate_id);
        let mut forged_snapshot = json!({
            "title": "forged",
            "specification": "forged",
            "owner_persona": null,
            "assignee_agent_id": null,
            "checked_out_by": null,
            "checked_out_until": null,
            "blocked_by_task_id": null,
            "workspace_attachment_paths": [],
            "capability_refs": [],
            "dependencies": [],
            "description": "forged",
            "status": "active",
            "sort_order": 1,
            "parent_goal_id": null,
            "paperclip_goal_id": null,
            "paperclip_snapshot": {},
            "parent_project_id": null,
            "kind": "work"
        });
        forged_snapshot["company_id"] = json!(other_company);
        forged_snapshot[aggregate_key] = json!(aggregate_id);
        event[field] = forged_snapshot;
        let rejected = sqlx::query_scalar::<_, SqlxJson<Value>>(
            "SELECT company_event_replay_payload($1,$2,2,$3)",
        )
        .bind(aggregate_kind)
        .bind(event_type)
        .bind(SqlxJson(event))
        .fetch_one(&pool)
        .await
        .expect_err("forged v2 snapshot identity must fail closed");
        assert_eq!(database_code(&rejected).as_deref(), Some("23514"));
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn v2_replay_dispatch_and_upcasters_are_granted_to_governed_roles(pool: PgPool) {
    for role in [
        "hsm_admin",
        "hsm_company_runtime",
        "hsm_company_readonly",
        "hsm_company_executor",
        "hsm_company_reconciler",
    ] {
        let granted: bool = sqlx::query_scalar(
            "SELECT has_function_privilege($1, 'public.company_event_replay_payload(text,text,integer,jsonb)'::regprocedure, 'EXECUTE')
                    AND has_function_privilege($1, 'public.company_upcast_task_metadata_v2_to_replay(jsonb)'::regprocedure, 'EXECUTE')
                    AND has_function_privilege($1, 'public.company_upcast_goal_v2_to_replay(jsonb)'::regprocedure, 'EXECUTE')
                    AND has_function_privilege($1, 'public.company_upcast_project_v2_to_replay(jsonb)'::regprocedure, 'EXECUTE')",
        )
        .bind(role)
        .fetch_one(&pool)
        .await
        .expect("inspect v2 replay grants");
        assert!(granted, "{role} must be able to invoke v2 replay dispatch");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn legacy_v1_baselines_can_transition_into_v2_identity_events(pool: PgPool) {
    let company_id = seed_company(&pool, "snapshot-identity-mixed-history").await;

    let task_id = Uuid::new_v4();
    sqlx::query(
        "ALTER TABLE public.tasks DISABLE TRIGGER company_tasks_metadata_baseline_before_insert",
    )
    .execute(&pool)
    .await
    .expect("disable task metadata baseline trigger");
    sqlx::query(
        "INSERT INTO tasks(id,company_id,title,display_number) VALUES($1,$2,'legacy task',1)",
    )
    .bind(task_id)
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("seed task projection without a new baseline");
    sqlx::query(
        "ALTER TABLE public.tasks ENABLE TRIGGER company_tasks_metadata_baseline_before_insert",
    )
    .execute(&pool)
    .await
    .expect("restore task metadata baseline trigger");
    let task_before = json!({
        "title": "legacy task",
        "specification": null,
        "owner_persona": null,
        "assignee_agent_id": null,
        "checked_out_by": null,
        "checked_out_until": null,
        "blocked_by_task_id": null,
        "workspace_attachment_paths": [],
        "capability_refs": [],
        "dependencies": []
    });
    let mut task_after = task_before.clone();
    task_after["title"] = json!("v2 task");
    sqlx::query(
        "INSERT INTO company_task_metadata_events(
             company_id,task_id,aggregate_version,event_type,schema_version,
             from_metadata,metadata,actor
         ) VALUES($1,$2,1,'task_metadata_baseline.v1',1,NULL,$3,'legacy-test')",
    )
    .bind(company_id)
    .bind(task_id)
    .bind(SqlxJson(task_before.clone()))
    .execute(&pool)
    .await
    .expect("append legacy task baseline");
    sqlx::query("SELECT company_task_metadata_append_transition($1,$2,$3,$4)")
        .bind(company_id)
        .bind(task_id)
        .bind(SqlxJson(task_before))
        .bind(SqlxJson(task_after.clone()))
        .execute(&pool)
        .await
        .expect("append v2 task transition after v1 baseline");
    let task_replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT metadata,aggregate_version,deleted FROM company_replay_task_metadata($1,$2)",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("replay mixed task history");
    assert_eq!(task_replay.0 .0, task_after);
    assert_eq!(task_replay.1, 2);
    assert!(!task_replay.2);

    let goal_id = Uuid::new_v4();
    sqlx::query(
        "ALTER TABLE public.goals DISABLE TRIGGER company_goals_event_baseline_before_insert",
    )
    .execute(&pool)
    .await
    .expect("disable goal baseline trigger");
    sqlx::query("INSERT INTO goals(id,company_id,title) VALUES($1,$2,'legacy goal')")
        .bind(goal_id)
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("seed goal projection without a new baseline");
    sqlx::query(
        "ALTER TABLE public.goals ENABLE TRIGGER company_goals_event_baseline_before_insert",
    )
    .execute(&pool)
    .await
    .expect("restore goal baseline trigger");
    let goal_before = json!({
        "title": "legacy goal",
        "description": null,
        "status": "active",
        "parent_goal_id": null,
        "sort_order": 0,
        "paperclip_goal_id": null,
        "paperclip_snapshot": {}
    });
    let mut goal_after = goal_before.clone();
    goal_after["status"] = json!("done");
    sqlx::query(
        "INSERT INTO company_goal_events(
             company_id,goal_id,aggregate_version,event_type,schema_version,
             from_snapshot,snapshot,actor
         ) VALUES($1,$2,1,'goal_baseline.v1',1,NULL,$3,'legacy-test')",
    )
    .bind(company_id)
    .bind(goal_id)
    .bind(SqlxJson(goal_before.clone()))
    .execute(&pool)
    .await
    .expect("append legacy goal baseline");
    sqlx::query("SELECT company_goal_append_transition($1,$2,$3,$4)")
        .bind(company_id)
        .bind(goal_id)
        .bind(SqlxJson(goal_before))
        .bind(SqlxJson(goal_after.clone()))
        .execute(&pool)
        .await
        .expect("append v2 goal transition after v1 baseline");
    let goal_replay: (SqlxJson<Value>, i64, bool) =
        sqlx::query_as("SELECT snapshot,aggregate_version,deleted FROM company_replay_goal($1,$2)")
            .bind(company_id)
            .bind(goal_id)
            .fetch_one(&pool)
            .await
            .expect("replay mixed goal history");
    assert_eq!(goal_replay.0 .0, goal_after);
    assert_eq!(goal_replay.1, 2);
    assert!(!goal_replay.2);

    let project_id = Uuid::new_v4();
    sqlx::query(
        "ALTER TABLE public.projects DISABLE TRIGGER company_projects_event_baseline_before_insert",
    )
    .execute(&pool)
    .await
    .expect("disable project baseline trigger");
    sqlx::query("INSERT INTO projects(id,company_id,title) VALUES($1,$2,'legacy project')")
        .bind(project_id)
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("seed project projection without a new baseline");
    sqlx::query(
        "ALTER TABLE public.projects ENABLE TRIGGER company_projects_event_baseline_before_insert",
    )
    .execute(&pool)
    .await
    .expect("restore project baseline trigger");
    let project_before = json!({
        "title": "legacy project",
        "description": null,
        "status": "active",
        "sort_order": 0,
        "parent_project_id": null,
        "kind": "work"
    });
    let mut project_after = project_before.clone();
    project_after["kind"] = json!("research");
    sqlx::query(
        "INSERT INTO company_project_events(
             company_id,project_id,aggregate_version,event_type,schema_version,
             from_snapshot,snapshot,actor
         ) VALUES($1,$2,1,'project_baseline.v1',1,NULL,$3,'legacy-test')",
    )
    .bind(company_id)
    .bind(project_id)
    .bind(SqlxJson(project_before.clone()))
    .execute(&pool)
    .await
    .expect("append legacy project baseline");
    sqlx::query("SELECT company_project_append_transition($1,$2,$3,$4)")
        .bind(company_id)
        .bind(project_id)
        .bind(SqlxJson(project_before))
        .bind(SqlxJson(project_after.clone()))
        .execute(&pool)
        .await
        .expect("append v2 project transition after v1 baseline");
    let project_replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted FROM company_replay_project($1,$2)",
    )
    .bind(company_id)
    .bind(project_id)
    .fetch_one(&pool)
    .await
    .expect("replay mixed project history");
    assert_eq!(project_replay.0 .0, project_after);
    assert_eq!(project_replay.1, 2);
    assert!(!project_replay.2);
}
