//! Regression coverage for the distinct task-assignment authority boundary.

use super::*;

/// Review finding AG-3: `role` on a model-backed agent is a job title, not
/// authority. An admin-titled agent wired to a model adapter needs the same
/// separate `company_os:assignments` delegation the plain worker below
/// needs, because `assignment_mutation_guard_tx`'s owner/admin bypass
/// excludes model-backed agents.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn a_model_backed_admin_cannot_bypass_assignment_delegation(pool: PgPool) {
    let (company_id, _) = test_company_and_task(&pool, "model-admin-assignment-scope").await;
    let headers = governed_task_headers(&pool, company_id, "model-admin").await;
    sqlx::query(
        "UPDATE company_agents SET role='admin', adapter_type='claude_code' WHERE company_id=$1 AND name='model-admin'",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("wire the admin-titled agent to a model adapter");
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-model-admin-assignment-scope"),
        Some(pool.clone()),
    );
    let body = || CreateTaskBody {
        title: "model-admin self-checkout".into(),
        checked_out_by: Some("model-admin".into()),
        actor: Some("model-admin".into()),
        ..CreateTaskBody::default()
    };

    let refused = create_task_inner(state.clone(), company_id, headers.clone(), body())
        .await
        .expect_err("a model-backed admin carries no assignment bypass");
    assert_eq!(refused.0, StatusCode::FORBIDDEN);
    assert_eq!(refused.1["scope"], "company_os:assignments");
    let receipt: Value = sqlx::query_scalar(
        "SELECT payload FROM governance_events WHERE company_id=$1 AND action='task_create_refused' ORDER BY created_at DESC LIMIT 1",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("task creation refusal receipt");
    assert_eq!(receipt["reason"], "assignment delegation required");

    // Positive control: clearing the adapter wiring alone (no delegation
    // change) restores the owner/admin bypass, isolating the guard as the
    // only difference between refusal and success.
    sqlx::query(
        "UPDATE company_agents SET adapter_type=NULL WHERE company_id=$1 AND name='model-admin'",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("clear adapter wiring");
    let created = create_task_inner(state, company_id, headers, body())
        .await
        .expect("a human-titled admin bypasses assignment delegation");
    assert_eq!(created.0, StatusCode::CREATED);
    assert_eq!(created.1["task"]["checked_out_by"], "model-admin");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn task_scope_alone_cannot_assign_work(pool: PgPool) {
    let (company_id, _) = test_company_and_task(&pool, "assignment-scope-required").await;
    let headers = governed_task_headers(&pool, company_id, "manager").await;
    let manager_id: Uuid =
        sqlx::query_scalar("SELECT id FROM company_agents WHERE company_id=$1 AND name='manager'")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    sqlx::query(
        "INSERT INTO company_agents(company_id,name,role,status,reports_to) VALUES($1,'builder','worker','active',$2)",
    )
    .bind(company_id)
    .bind(manager_id)
    .execute(&pool)
    .await
    .unwrap();
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-assignment-scope-required"),
        Some(pool.clone()),
    );
    let body = || CreateTaskBody {
        title: "delegated work".into(),
        owner_persona: Some("builder".into()),
        actor: Some("manager".into()),
        ..CreateTaskBody::default()
    };

    let refused = create_task_inner(state.clone(), company_id, headers.clone(), body())
        .await
        .expect_err("a task grant alone must not authorize assignment");
    assert_eq!(refused.0, StatusCode::FORBIDDEN);
    assert_eq!(refused.1["scope"], "company_os:assignments");
    let receipt: Value = sqlx::query_scalar(
        "SELECT payload FROM governance_events WHERE company_id=$1 AND action='task_create_refused' ORDER BY created_at DESC LIMIT 1",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("task creation refusal receipt");
    assert_eq!(receipt["reason"], "assignment delegation required");

    delegate_assignment_scope(&pool, company_id, "manager", manager_id).await;
    let created = create_task_inner(state, company_id, headers, body())
        .await
        .expect("a separate active assignment grant authorizes a down-tree assignment");
    assert_eq!(created.0, StatusCode::CREATED);
    assert_eq!(created.1["task"]["owner_persona"], "builder");
}

/// The desktop-worker chart exemption is narrow: an ordinary agent holding the
/// assignment grant is still bounded by its own subtree.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn assignment_grant_does_not_lift_the_chart_bound_for_ordinary_agents(pool: PgPool) {
    let (company_id, _) = test_company_and_task(&pool, "assignment-chart-bound").await;
    let headers = governed_task_headers(&pool, company_id, "manager").await;
    let manager_id: Uuid =
        sqlx::query_scalar("SELECT id FROM company_agents WHERE company_id=$1 AND name='manager'")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    sqlx::query(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'peer','worker','active')",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .unwrap();
    delegate_assignment_scope(&pool, company_id, "manager", manager_id).await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-assignment-chart-bound"),
        Some(pool.clone()),
    );
    let refused = create_task_inner(
        state,
        company_id,
        headers,
        CreateTaskBody {
            title: "sideways work".into(),
            owner_persona: Some("peer".into()),
            actor: Some("manager".into()),
            ..CreateTaskBody::default()
        },
    )
    .await
    .expect_err("an assignment grant must not reach outside the actor's subtree");
    assert_eq!(refused.0, StatusCode::FORBIDDEN);
    assert_eq!(refused.1["field"], "owner_persona");
}
