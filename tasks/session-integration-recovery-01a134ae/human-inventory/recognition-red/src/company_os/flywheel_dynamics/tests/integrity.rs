use super::*;
use axum::{
    body::{to_bytes, Body},
    http::{Method, Request},
};
use tower::ServiceExt;
mod outcome_boundaries;
async fn post_selection_as(
    state: ConsoleState,
    company_id: Uuid,
    task_id: Uuid,
    key: &str,
    agent_ref: &str,
) -> (StatusCode, Value) {
    let author = super::super::super::flywheel_selector::tests::seed_selection_test_author(
        state
            .company_db
            .as_ref()
            .expect("selection tests require Company OS PostgreSQL"),
        company_id,
    )
    .await;
    let response = super::super::super::flywheel_selector::router()
        .with_state(state)
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!(
                    "/api/company/companies/{company_id}/flywheel/selection-decisions"
                ))
                .header("content-type", "application/json")
                .header(
                    crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                    author.token,
                )
                .body(Body::from(
                    json!({"task_id":task_id,"idempotency_key":key,"agent_ref":agent_ref})
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

async fn apply_selection_claim(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
    decision_key: &str,
    bead_id: &str,
) {
    let (decision_id, receipt_id): (Uuid, Uuid) = sqlx::query_as(
        "SELECT id,receipt_id FROM company_flywheel_selection_decisions WHERE company_id=$1 AND idempotency_key=$2",
    )
    .bind(company_id)
    .bind(decision_key)
    .fetch_one(pool)
    .await
    .unwrap();
    let operation_id = super::settled_outbox_fixture(
        pool,
        company_id,
        task_id,
        bead_id,
        "claim",
        &format!("claim-{decision_key}"),
        &format!("hash-{decision_key}"),
        receipt_id,
        "applied",
        Utc::now(),
    )
    .await;
    sqlx::query("INSERT INTO company_flywheel_claim_handoffs(decision_id,company_id,operation_id) VALUES($1,$2,$3)")
        .bind(decision_id).bind(company_id).bind(operation_id).execute(pool).await.unwrap();
}

async fn complete_bead(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
    bead_id: &str,
    outcome: &str,
) {
    sqlx::query("INSERT INTO bead_task_correlations(company_id,bead_id,task_id,phase,provenance,created_by) VALUES($1,$2,$3,'linked','test','test') ON CONFLICT DO NOTHING")
        .bind(company_id).bind(bead_id).bind(task_id).execute(pool).await.unwrap();
    let run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,status,finished_at) VALUES($1,$2,$3,now()) RETURNING id",
    ).bind(company_id).bind(task_id).bind(outcome).fetch_one(pool).await.unwrap();
    let receipt_id: Uuid = sqlx::query_scalar(
        "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload) VALUES($1,'test','task_run_finished','task',$2,'{}') RETURNING id",
    ).bind(company_id).bind(task_id.to_string()).fetch_one(pool).await.unwrap();
    sqlx::query("INSERT INTO bead_task_correlations(company_id,bead_id,task_id,run_id,receipt_id,phase,outcome,provenance,created_by) VALUES($1,$2,$3,$4,$5,'completed',$6,'test','test')")
        .bind(company_id).bind(bead_id).bind(task_id).bind(run_id).bind(receipt_id).bind(outcome)
        .execute(pool).await.unwrap();
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn concentration_normalizes_agent_case_and_uses_selected_slates_for_skill_share(
    pool: PgPool,
) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('dynamics-identity','Dynamics Identity') RETURNING id",
    ).fetch_one(&pool).await.unwrap();
    sqlx::query("INSERT INTO company_agents(company_id,name,capabilities) VALUES($1,'Alice','rust,sql'),($1,'Bob','rust,sql')")
        .bind(company_id).execute(&pool).await.unwrap();
    let mut tasks = Vec::new();
    for (index, skill) in ["rust", "rust", "sql"].into_iter().enumerate() {
        tasks.push(sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO tasks(company_id,title,state,display_number,capability_refs) VALUES($1,$2,'open',$3,jsonb_build_array(jsonb_build_object('kind','skill','ref',$4::text))) RETURNING id",
        ).bind(company_id).bind(format!("identity {index}")).bind(index as i32 + 1).bind(skill)
          .fetch_one(&pool).await.unwrap());
    }
    let state = ConsoleState::new("/tmp/hsm-flywheel-identity".into(), Some(pool.clone()));
    for (index, agent) in ["Alice", "alice", "Bob"].into_iter().enumerate() {
        let (status, body) = post_selection_as(
            state.clone(),
            company_id,
            tasks[index],
            &format!("identity-{index}"),
            agent,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    let (_, report) = get_report(state, company_id).await;
    let concentration = &report["windows"][0]["concentration"];
    let close = |actual: f64, expected: f64| assert!((actual - expected).abs() < 1e-9);
    assert_eq!(concentration["topAgent"], "alice");
    close(concentration["topAgentShare"].as_f64().unwrap(), 2.0 / 3.0);
    close(concentration["selectionHhi"].as_f64().unwrap(), 5.0 / 9.0);
    close(
        concentration["selectionEntropyNats"].as_f64().unwrap(),
        -(2.0_f64 / 3.0).ln() * 2.0 / 3.0 - (1.0_f64 / 3.0).ln() / 3.0,
    );
    assert_eq!(concentration["topRequiredSkill"], "rust");
    close(
        concentration["topRequiredSkillSelectedSlateShare"]
            .as_f64()
            .unwrap(),
        2.0 / 3.0,
    );
    assert_eq!(
        concentration["requiredSkillShareDenominator"],
        "selected_decision_slates"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn generic_completions_remain_censored_across_handoffs_beads_and_repeated_decisions(
    pool: PgPool,
) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('dynamics-outcomes','Dynamics Outcomes') RETURNING id",
    ).fetch_one(&pool).await.unwrap();
    let foreign_company: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('dynamics-foreign','Dynamics Foreign') RETURNING id",
    ).fetch_one(&pool).await.unwrap();
    let mut tasks = Vec::new();
    for (index, title) in ["Positive", "Cross bead", "Repeated claim", "Censored"]
        .into_iter()
        .enumerate()
    {
        tasks.push(sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,$2,'open',$3) RETURNING id",
        ).bind(company_id).bind(title).bind(index as i32 + 1).fetch_one(&pool).await.unwrap());
    }
    let foreign_task: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Foreign','open',1) RETURNING id",
    ).bind(foreign_company).fetch_one(&pool).await.unwrap();
    let state = ConsoleState::new("/tmp/hsm-flywheel-outcomes".into(), Some(pool.clone()));

    for (task, key) in [
        (tasks[0], "positive"),
        (tasks[1], "cross"),
        (tasks[2], "repeat-old"),
        (tasks[2], "repeat-new"),
        (tasks[3], "censored"),
    ] {
        assert_eq!(
            post_selection(state.clone(), company_id, task, key).await.0,
            StatusCode::OK
        );
    }
    assert_eq!(
        post_selection(state.clone(), foreign_company, foreign_task, "foreign")
            .await
            .0,
        StatusCode::OK
    );
    apply_selection_claim(&pool, company_id, tasks[0], "positive", "bead-positive").await;
    complete_bead(&pool, company_id, tasks[0], "bead-positive", "success").await;
    apply_selection_claim(&pool, company_id, tasks[1], "cross", "bead-selected").await;
    complete_bead(&pool, company_id, tasks[1], "bead-other", "error").await;
    apply_selection_claim(&pool, company_id, tasks[2], "repeat-old", "bead-repeat-old").await;
    apply_selection_claim(&pool, company_id, tasks[2], "repeat-new", "bead-repeat").await;
    complete_bead(&pool, company_id, tasks[2], "bead-repeat", "error").await;

    let (status, report) = get_report(state, company_id).await;
    assert_eq!(status, StatusCode::OK, "{report}");
    let outcomes = &report["windows"][0]["observedOutcomes"];
    assert_eq!(report["windows"][0]["decisionSlates"], 5);
    assert_eq!(outcomes["positive"], 0);
    assert_eq!(outcomes["negative"], 0);
    assert_eq!(
        outcomes["missingCensored"], 5,
        "generic receipts, wrong-bead evidence, repeated decisions, and unclaimed work stay censored"
    );
    assert_eq!(outcomes["missingCountsAsSuccess"], false);
    assert_eq!(outcomes["missingCountsAsZero"], false);

    let foreign_write = sqlx::query(
        r#"INSERT INTO company_flywheel_selection_slate_candidates
           (company_id,slate_id,task_id,rank,selected,score,score_components,
            score_components_digest,required_skills,matched_skills,capability_fit,
            evidence_status,selector_version,evaluated_at)
           VALUES($1,$2,$3,1,true,0,'[]',$4,'[]','[]','not_required','not_linked',$5,now())"#,
    )
    .bind(company_id)
    .bind(Uuid::new_v4())
    .bind(foreign_task)
    .bind("0".repeat(64))
    .bind(super::super::super::flywheel_selector::SELECTOR_VERSION)
    .execute(&pool)
    .await;
    assert!(
        foreign_write.is_err(),
        "candidate task FK must be tenant scoped"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn report_sanitizes_database_failures(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('dynamics-db-error','Dynamics DB Error') RETURNING id",
    ).fetch_one(&pool).await.unwrap();
    sqlx::query("DROP TABLE company_flywheel_selection_slates CASCADE")
        .execute(&pool)
        .await
        .unwrap();
    let state = ConsoleState::new("/tmp/hsm-flywheel-db-error".into(), Some(pool));
    let (status, body) = get_report(state, company_id).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(body["error"], "Internal database error");
    assert!(!body.to_string().contains("relation"));
}
