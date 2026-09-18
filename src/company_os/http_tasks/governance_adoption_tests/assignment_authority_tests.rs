//! Regression coverage for the distinct task-assignment authority boundary.

use super::*;

#[sqlx::test(migrations = "./migrations")]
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

    delegate_assignment_scope(&pool, company_id, "manager", manager_id).await;
    let created = create_task_inner(state, company_id, headers, body())
        .await
        .expect("a separate active assignment grant authorizes a down-tree assignment");
    assert_eq!(created.0, StatusCode::CREATED);
    assert_eq!(created.1["task"]["owner_persona"], "builder");
}
