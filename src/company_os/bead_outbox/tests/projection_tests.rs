use super::*;
use crate::company_os::bead_correlation::link_bead_to_task;
use crate::company_os::work_package_governance::hash_principal_token;
use axum::body::{to_bytes, Body};
use axum::http::Request;
use sqlx::PgPool;
use tower::ServiceExt;

const EXECUTOR: &str = "test-beads-executor";

struct World {
    company_id: Uuid,
    pool: PgPool,
    state: ConsoleState,
}

/// A company with the projection owner and one enrolled worker. The routes run
/// as the runtime role, which is what the served console uses.
async fn world(pool: &PgPool, slug: &str) -> World {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .unwrap();
    agent(
        pool,
        company_id,
        "worker-1",
        "worker",
        Some("beads-outbox-worker"),
    )
    .await;
    agent(pool, company_id, "codex", "engineer", None).await;
    let runtime = sqlx::postgres::PgPoolOptions::new()
        .max_connections(4)
        .after_connect(|connection, _| {
            Box::pin(async move {
                sqlx::query("SET ROLE hsm_company_runtime")
                    .execute(connection)
                    .await?;
                Ok(())
            })
        })
        .connect_with(pool.connect_options().as_ref().clone())
        .await
        .unwrap();
    World {
        company_id,
        pool: pool.clone(),
        state: ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-beads-projection"),
            Some(runtime),
        ),
    }
}

/// An active agent whose access token is its own name.
async fn agent(pool: &PgPool, company_id: Uuid, name: &str, role: &str, adapter: Option<&str>) {
    sqlx::query(
        r#"WITH agent AS (
               INSERT INTO company_agents(company_id,name,role,adapter_type,status)
               VALUES($1,$2,$3,$4,'active') RETURNING id
           )
           INSERT INTO company_principal_tokens(
               company_id,principal,token_hash,created_by,principal_kind,principal_id)
           SELECT $1,$2,$5,'test','company_agent',id FROM agent"#,
    )
    .bind(company_id)
    .bind(name)
    .bind(role)
    .bind(adapter)
    .bind(hash_principal_token(&format!("{name}-{company_id}")))
    .execute(pool)
    .await
    .unwrap();
}

fn bead(id: &str, status: &str, ready: bool, minute: u32) -> Value {
    json!({
        "bead_id": id,
        "status": status,
        "ready": ready,
        "updated_at": format!("2026-01-01T00:{minute:02}:00Z"),
        "title": format!("{id}: projected"),
        "specification": format!("Canonical Bead: {id}"),
        "priority": 60,
        "capability_refs": [{"kind": "ticket", "ref": id}, {"kind": "mode", "ref": "unattended"}],
    })
}

impl World {
    async fn send(
        &self,
        beads: Value,
        principal: &str,
        executor: Option<&str>,
    ) -> (StatusCode, Value) {
        let company_id = self.company_id;
        let mut request = Request::builder()
            .method("POST")
            .uri(format!(
                "/api/company/companies/{company_id}/beads/projection/apply"
            ))
            .header("content-type", "application/json")
            .header("x-hsm-principal-token", format!("{principal}-{company_id}"));
        if let Some(executor) = executor {
            request = request.header("x-hsm-beads-outbox-executor", executor);
        }
        let body = json!({
            "reconciliation_id": Uuid::new_v4(),
            "source_revision": format!(
                "beads-snapshot-sha256:{};epoch-sha256:{}", "a".repeat(64), "b".repeat(64)
            ),
            "beads": beads,
        });
        let response = router()
            .with_state(self.state.clone())
            .oneshot(request.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    /// One Bead from the enrolled worker, which must settle in one outcome.
    async fn apply(&self, bead: Value) -> Value {
        let (status, body) = self.send(json!([bead]), "worker-1", Some(EXECUTOR)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let outcomes = body["outcomes"].as_array().unwrap();
        assert_eq!(outcomes.len(), 1, "{body}");
        outcomes[0].clone()
    }

    async fn task_count(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM tasks WHERE company_id=$1")
            .bind(self.company_id)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn state(&self, outcome: &Value) -> String {
        sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1::uuid")
            .bind(outcome["task_id"].as_str().unwrap())
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn update(&self, sql: &str, outcome: &Value) {
        sqlx::query(sql)
            .bind(outcome["task_id"].as_str().unwrap())
            .execute(&self.pool)
            .await
            .unwrap();
    }
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn one_task_follows_its_bead_and_a_reopened_bead_gets_a_new_one(pool: PgPool) {
    let world = world(&pool, "projection-lifecycle").await;
    let created = world.apply(bead("hsm-a", "open", true, 1)).await;
    assert_eq!(created["outcome"], "created");
    assert_eq!(world.state(&created).await, "open");
    let (owner, spec): (String, String) =
        sqlx::query_as("SELECT owner_persona, specification FROM tasks WHERE id=$1::uuid")
            .bind(created["task_id"].as_str().unwrap())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(owner, "codex");
    assert_eq!(spec, "Canonical Bead: hsm-a");

    for (facts, outcome, state) in [
        (bead("hsm-a", "open", true, 1), "unchanged", "open"),
        (bead("hsm-a", "blocked", false, 2), "moved", "blocked"),
        (bead("hsm-a", "in_progress", false, 3), "moved", "open"),
        (bead("hsm-a", "closed", false, 5), "moved", "cancelled"),
        (bead("hsm-a", "closed", false, 5), "unchanged", "cancelled"),
        // An old snapshot arriving late must not resurrect the work.
        (bead("hsm-a", "open", true, 4), "unchanged", "cancelled"),
    ] {
        let got = world.apply(facts).await;
        assert_eq!(got["outcome"], outcome, "{got}");
        assert_eq!(got["task_id"], created["task_id"]);
        assert_eq!(got["state"], state);
        assert_eq!(world.state(&created).await, state);
    }
    assert_eq!(world.task_count().await, 1);

    // The Bead's own clock decides, not the time this host ended the task.
    let reopened = world.apply(bead("hsm-a", "open", false, 6)).await;
    assert_eq!(reopened["outcome"], "created");
    assert_eq!(reopened["state"], "blocked");
    assert_ne!(reopened["task_id"], created["task_id"]);
    assert_eq!(world.state(&reopened).await, "blocked");
    assert_eq!(world.state(&created).await, "cancelled");
    // The ended task no longer counts against the live one.
    let claimed = world
        .send(
            json!([bead("hsm-a", "in_progress", false, 7)]),
            "worker-1",
            Some(EXECUTOR),
        )
        .await
        .1;
    assert_eq!(world.state(&reopened).await, "open", "{claimed}");

    let receipts: Vec<(String, String)> = sqlx::query_as(
        r#"SELECT actor, origin FROM governance_events
           WHERE company_id=$1 AND action='beads_projection_applied'"#,
    )
    .bind(world.company_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        receipts.len(),
        6,
        "one receipt per change, none for repeats"
    );
    assert!(receipts
        .iter()
        .all(|(actor, origin)| actor == "worker-1" && origin == "system"));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn live_work_human_holds_and_foreign_tasks_are_left_alone(pool: PgPool) {
    let world = world(&pool, "projection-boundaries").await;

    let running = world.apply(bead("hsm-run", "open", true, 1)).await;
    world
        .update(
            "UPDATE tasks SET state='in_progress' WHERE id=$1::uuid",
            &running,
        )
        .await;
    sqlx::query(
        r#"INSERT INTO agent_runs(company_id,task_id,status,external_system)
           VALUES($1,$2::uuid,'running','hsm')"#,
    )
    .bind(world.company_id)
    .bind(running["task_id"].as_str().unwrap())
    .execute(&pool)
    .await
    .unwrap();
    let working = world.apply(bead("hsm-run", "in_progress", false, 2)).await;
    assert_eq!(working["outcome"], "unchanged");
    let closing = world.apply(bead("hsm-run", "closed", false, 3)).await;
    assert_eq!(
        (&closing["outcome"], &closing["reason"]),
        (&json!("deferred"), &json!("active_run"))
    );
    assert_eq!(world.state(&running).await, "in_progress");

    let held = world.apply(bead("hsm-hold", "open", true, 1)).await;
    world
        .update(
            "UPDATE tasks SET requires_human=true WHERE id=$1::uuid",
            &held,
        )
        .await;
    let closing = world.apply(bead("hsm-hold", "closed", false, 2)).await;
    assert_eq!(closing["outcome"], "held");
    assert_eq!(world.state(&held).await, "open");

    // A task somebody else linked to the Bead is not the projection's to move.
    let foreign: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'foreign',900) RETURNING id",
    )
    .bind(world.company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    link_bead_to_task(
        &pool,
        world.company_id,
        "hsm-foreign",
        foreign,
        "manual",
        "owner",
    )
    .await
    .unwrap();
    let ignored = world.apply(bead("hsm-foreign", "closed", false, 1)).await;
    assert_eq!(ignored["outcome"], "unchanged");
    assert!(ignored.get("task_id").is_none());
    assert_eq!(world.state(&json!({"task_id": foreign})).await, "open");

    link_bead_to_task(
        &pool,
        world.company_id,
        "hsm-repair",
        foreign,
        WORLD_REPAIR_PROVENANCE,
        "owner",
    )
    .await
    .unwrap();
    let before = world.task_count().await;
    let repair = world.apply(bead("hsm-repair", "open", true, 1)).await;
    assert_eq!(repair["reason"], "world_repair_owns_bead");
    assert_eq!(world.task_count().await, before);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn only_the_worker_on_the_executor_lane_may_apply(pool: PgPool) {
    let world = world(&pool, "projection-identity").await;
    let facts = json!([bead("hsm-id", "open", true, 1)]);
    let (status, _) = world.send(facts.clone(), "worker-1", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "token without host lane");
    let (status, refused) = world.send(facts.clone(), "codex", Some(EXECUTOR)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["code"], "projection_executor_required");

    // The caller reports facts. It cannot name a state, an owner or a grant.
    for (field, value) in [
        ("state", json!("done")),
        ("owner_persona", json!("worker-1")),
        ("capability_refs", json!([{"kind": "tool", "ref": "bash"}])),
    ] {
        let mut forged = bead("hsm-id", "open", true, 1);
        forged[field] = value;
        let (status, _) = world
            .send(json!([forged]), "worker-1", Some(EXECUTOR))
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{field}");
    }
    let many: Vec<Value> = (0..=MAX_BEADS)
        .map(|n| bead(&format!("hsm-{n}"), "open", true, 1))
        .collect();
    let (status, _) = world.send(json!(many), "worker-1", Some(EXECUTOR)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(world.task_count().await, 0);

    sqlx::query(
        "UPDATE company_agents SET status='inactive' WHERE company_id=$1 AND role='worker'",
    )
    .bind(world.company_id)
    .execute(&pool)
    .await
    .unwrap();
    let (status, _) = world.send(facts, "worker-1", Some(EXECUTOR)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "revoked worker");
    assert_eq!(world.task_count().await, 0);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn a_refused_bead_does_not_stop_the_others_and_races_create_one_task(pool: PgPool) {
    let world = world(&pool, "projection-batch").await;
    let mut bad = bead("hsm-bad", "open", true, 1);
    bad["title"] = json!(" ");
    let (status, body) = world
        .send(
            json!([bad, bead("hsm-good", "open", true, 1)]),
            "worker-1",
            Some(EXECUTOR),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["outcomes"][0]["outcome"], "refused");
    assert_eq!(body["outcomes"][0]["reason"], "bead_facts_invalid");
    assert_eq!(body["outcomes"][1]["outcome"], "created");

    let (left, right) = tokio::join!(
        world.apply(bead("hsm-race", "open", true, 1)),
        world.apply(bead("hsm-race", "open", true, 1)),
    );
    assert_eq!(left["task_id"], right["task_id"]);
    assert_eq!(world.task_count().await, 2);

    sqlx::query("UPDATE company_agents SET status='inactive' WHERE company_id=$1 AND name='codex'")
        .bind(world.company_id)
        .execute(&pool)
        .await
        .unwrap();
    let ownerless = world.apply(bead("hsm-new", "open", true, 1)).await;
    assert_eq!(ownerless["outcome"], "refused");
    assert_eq!(ownerless["reason"], "projection_owner_missing");
    assert_eq!(world.task_count().await, 2);
}
