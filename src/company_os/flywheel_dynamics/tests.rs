use super::*;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request},
};
use sqlx::types::Json as SqlxJson;
use tower::ServiceExt;

async fn post_selection(
    state: ConsoleState,
    company_id: Uuid,
    task_id: Uuid,
    key: &str,
) -> (StatusCode, Value) {
    let author = super::super::flywheel_selector::tests::seed_selection_test_author(
        state
            .company_db
            .as_ref()
            .expect("selection tests require Company OS PostgreSQL"),
        company_id,
    )
    .await;
    let response = super::super::flywheel_selector::router()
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
                    json!({"task_id":task_id,"idempotency_key":key}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

async fn get_report(state: ConsoleState, company_id: Uuid) -> (StatusCode, Value) {
    let response = router()
        .with_state(state)
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri(format!(
                    "/api/company/companies/{company_id}/flywheel/dynamics"
                ))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

async fn record_hold(pool: &PgPool, company_id: Uuid, task_id: Uuid) {
    let receipt_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO governance_events(
               company_id,actor,action,subject_type,subject_id,payload,severity,origin
           ) VALUES($1,'operator','authored_admission_override_applied','task',$2,'{}','info','system')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id.to_string())
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO company_flywheel_admission_overrides(
               company_id,task_id,action,reason,actor,receipt_id
           ) VALUES($1,$2,'hold','operator hold under dynamics test','operator',$3)"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(receipt_id)
    .execute(pool)
    .await
    .unwrap();
}

#[allow(clippy::too_many_arguments)]
async fn settled_outbox_fixture(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
    bead_id: &str,
    operation: &str,
    idempotency_key: &str,
    request_hash: &str,
    receipt_id: Uuid,
    event_kind: &str,
    settled_at: chrono::DateTime<Utc>,
) -> Uuid {
    let operation_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_bead_outbox_operations(
               company_id,bead_id,task_id,operation,idempotency_key,request_hash,
               status,receipt_id,created_by)
           VALUES($1,$2,$3,$4,$5,$6,'prepared',$7,'test') RETURNING id"#,
    )
    .bind(company_id)
    .bind(bead_id)
    .bind(task_id)
    .bind(operation)
    .bind(idempotency_key)
    .bind(request_hash)
    .bind(receipt_id)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO company_bead_outbox_events(operation_id,sequence,kind,created_at,effect_at) VALUES($1,0,'prepared',$2,$2)",
    )
    .bind(operation_id)
    .bind(settled_at - chrono::Duration::milliseconds(2))
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("UPDATE company_bead_outbox_operations SET status='executing' WHERE id=$1")
        .bind(operation_id)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO company_bead_outbox_events(operation_id,sequence,kind,created_at,effect_at) VALUES($1,1,'executing',$2,$2)",
    )
    .bind(operation_id)
    .bind(settled_at - chrono::Duration::milliseconds(1))
    .execute(pool)
    .await
    .unwrap();
    let attempt_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_bead_outbox_attempts(
               operation_id,attempt_number,execution_key,executor_identity,executor_version,
               expected_before,expected_after,started_at)
           VALUES($1,1,$2,'flywheel-test-fixture','v1','before','after',$3)
           RETURNING id"#,
    )
    .bind(operation_id)
    .bind(format!("fixture-{operation_id}"))
    .bind(settled_at - chrono::Duration::milliseconds(1))
    .fetch_one(pool)
    .await
    .unwrap();
    let classification = if event_kind.contains("refused") {
        "refused"
    } else if event_kind == "reconciled_applied" {
        "lost_success"
    } else {
        "applied"
    };
    let external_status = if matches!(classification, "applied" | "lost_success") {
        "in_progress"
    } else {
        "open"
    };
    let observation = json!({
        "classification":classification,
        "external_status":external_status
    });
    let resolution_hash = "f".repeat(64);
    sqlx::query(
        r#"INSERT INTO company_bead_outbox_attempt_results(
               attempt_id,resolution_hash,classification,external_status,detail,recorded_at)
           VALUES($1,$2,$3,$4,$5,$6)"#,
    )
    .bind(attempt_id)
    .bind(&resolution_hash)
    .bind(classification)
    .bind(external_status)
    .bind(SqlxJson(observation.clone()))
    .bind(settled_at)
    .execute(pool)
    .await
    .unwrap();
    let status = if matches!(classification, "applied" | "lost_success") {
        "applied"
    } else {
        "refused"
    };
    sqlx::query(
        "UPDATE company_bead_outbox_operations SET status=$2,external_observation=$3,resolution_hash=$4 WHERE id=$1",
    )
    .bind(operation_id)
    .bind(status)
    .bind(SqlxJson(observation))
    .bind(resolution_hash)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO company_bead_outbox_events(operation_id,sequence,kind,detail,created_at,effect_at) VALUES($1,2,$2,'{}',$3,$3)",
    )
    .bind(operation_id)
    .bind(event_kind)
    .bind(settled_at)
    .execute(pool)
    .await
    .unwrap();
    operation_id
}

#[sqlx::test(migrations = "./migrations")]
async fn effective_hold_excludes_live_selection_and_frontier_but_preserves_prior_slate(
    pool: PgPool,
) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('dynamics-held-frontier','Dynamics Held Frontier') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let held: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,priority,display_number,created_at) VALUES($1,'Held oldest','open',20,1,now()-interval '12 hours') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let ready: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,priority,display_number,created_at) VALUES($1,'Ready recent','open',1,2,now()-interval '1 hour') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-flywheel-held-frontier"),
        Some(pool.clone()),
    );

    let (status, selection) =
        post_selection(state.clone(), company_id, ready, "before-effective-hold").await;
    assert_eq!(status, StatusCode::OK, "{selection}");
    let recorded_tasks: Vec<Uuid> = sqlx::query_scalar(
        "SELECT task_id FROM company_flywheel_selection_slate_candidates WHERE company_id=$1 ORDER BY rank",
    )
    .bind(company_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(recorded_tasks, vec![held, ready]);

    record_hold(&pool, company_id, held).await;

    let recommendations =
        super::super::flywheel_selector::rank_ready_tasks(&pool, company_id, None, 20)
            .await
            .unwrap();
    assert_eq!(
        recommendations
            .iter()
            .map(|candidate| candidate.task_id)
            .collect::<Vec<_>>(),
        vec![ready],
        "effective holds must be absent from current selector recommendations"
    );

    let frontier = load_frontier(&pool, company_id).await.unwrap();
    assert_eq!(frontier.ready_count, 1);
    let oldest = frontier.oldest_ready_age_hours.unwrap();
    let average = frontier.average_ready_age_hours.unwrap();
    assert!(
        (0.5..2.0).contains(&oldest),
        "held 12-hour task leaked into oldest age: {oldest}"
    );
    assert!(
        (0.5..2.0).contains(&average),
        "held 12-hour task leaked into average age: {average}"
    );

    let (status, report) = get_report(state, company_id).await;
    assert_eq!(status, StatusCode::OK, "{report}");
    assert_eq!(report["readyFrontier"]["count"], 1);
    assert_eq!(report["windows"][0]["decisionSlates"], 1);
    assert_eq!(report["windows"][0]["candidateExposures"], 2);
    let retained: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_flywheel_selection_slate_candidates WHERE company_id=$1 AND task_id=$2)",
    )
    .bind(company_id)
    .bind(held)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(
        retained,
        "a later hold must not rewrite historical exposure evidence"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn admission_flow_counts_direct_and_reconciled_claim_application(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('dynamics-claim-flow','Dynamics Claim Flow') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let fixtures = [
        ("claim", "applied"),
        ("claim", "reconciled_applied"),
        ("claim", "refused"),
        ("claim", "reconciled_refused"),
    ];
    for (index, (operation_kind, event_kind)) in fixtures.into_iter().enumerate() {
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,$2,'open',$3) RETURNING id",
        )
        .bind(company_id)
        .bind(format!("claim flow fixture {index}"))
        .bind((index + 1) as i32)
        .fetch_one(&pool)
        .await
        .unwrap();
        let receipt_id: Uuid = sqlx::query_scalar(
            "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,severity,origin) VALUES($1,'test','bead_outbox_fixture','task',$2,'{}','info','system') RETURNING id",
        )
        .bind(company_id)
        .bind(task_id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
        settled_outbox_fixture(
            &pool,
            company_id,
            task_id,
            &format!("hsm-claim-flow-{index}"),
            operation_kind,
            &format!("claim-flow-{index}"),
            &format!("request-{index}"),
            receipt_id,
            event_kind,
            Utc::now(),
        )
        .await;
    }

    let (_, _, flows) = load_window(&pool, company_id, 7).await.unwrap();
    assert_eq!(
        flows.admission_flow, 2,
        "only applied and reconciled_applied claim events are definitive admission flow"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn slate_seal_rejects_sparse_candidate_ranks(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('dynamics-sparse-ranks','Dynamics Sparse Ranks') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let selected_task: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Selected','open',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let other_task: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Other','open',2) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let author =
        super::super::flywheel_selector::tests::seed_selection_test_author(&pool, company_id).await;
    let receipt_id: Uuid = sqlx::query_scalar(
        "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,severity,origin) VALUES($1,'test','authored_flywheel_selection_recorded','task',$2,'{}','info','system') RETURNING id",
    )
    .bind(company_id)
    .bind(selected_task.to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    let decision_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_flywheel_selection_decisions(
               company_id,task_id,idempotency_key,selector_version,score,score_components,
               required_skills,matched_skills,capability_fit,recommendation,created_by,receipt_id,
               author_principal_kind,author_principal_id,author_principal_token_id
           ) VALUES($1,$2,'sparse-rank-decision',$3,1,'[]','[]','[]','not_required','{}',
                    'selection-test-author',$4,'company_agent',$5,$6)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(selected_task)
    .bind(super::super::flywheel_selector::SELECTOR_VERSION)
    .bind(receipt_id)
    .bind(author.principal_id)
    .bind(author.principal_token_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let slate_id = Uuid::new_v4();
    let evaluated_at = Utc::now();
    let mut tx = pool.begin().await.unwrap();
    for (task_id, rank, selected) in [(selected_task, 1_i16, true), (other_task, 3_i16, false)] {
        sqlx::query(
            r#"INSERT INTO company_flywheel_selection_slate_candidates(
                   company_id,slate_id,task_id,rank,selected,score,score_components,
                   score_components_digest,required_skills,matched_skills,capability_fit,
                   evidence_status,selector_version,evaluated_at)
               VALUES($1,$2,$3,$4,$5,1,'[]',$6,'[]','[]','not_required','not_linked',$7,$8)"#,
        )
        .bind(company_id)
        .bind(slate_id)
        .bind(task_id)
        .bind(rank)
        .bind(selected)
        .bind("0".repeat(64))
        .bind(super::super::flywheel_selector::SELECTOR_VERSION)
        .bind(evaluated_at)
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    let seal = sqlx::query(
        r#"INSERT INTO company_flywheel_selection_slates(
               id,company_id,decision_id,selected_task_id,selected_rank,selector_version,
               evaluated_at,eligible_candidate_count,returned_candidate_count)
           VALUES($1,$2,$3,$4,1,$5,$6,2,2)"#,
    )
    .bind(slate_id)
    .bind(company_id)
    .bind(decision_id)
    .bind(selected_task)
    .bind(super::super::flywheel_selector::SELECTOR_VERSION)
    .bind(evaluated_at)
    .execute(&mut *tx)
    .await;
    assert!(seal.is_err(), "sparse ranks 1,3 must not seal as count 2");
    tx.rollback().await.unwrap();
}

#[sqlx::test(migrations = "./migrations")]
async fn recorded_slates_include_unselected_candidates_replay_once_and_remain_inert(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('dynamics-source','Dynamics Source') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let high: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,priority,display_number,capability_refs) VALUES($1,'High','open',20,1,'[{\"kind\":\"skill\",\"ref\":\"rust\"}]') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let low: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,priority,display_number,capability_refs) VALUES($1,'Low','open',1,2,'[{\"kind\":\"skill\",\"ref\":\"sql\"}]') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-flywheel-dynamics"),
        Some(pool.clone()),
    );

    let (status, first) = post_selection(state.clone(), company_id, low, "dynamics-low").await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["replayed"], false);
    let (status, replay) = post_selection(state.clone(), company_id, low, "dynamics-low").await;
    assert_eq!(status, StatusCode::OK, "{replay}");
    assert_eq!(replay["replayed"], true);

    let slate_id: Uuid =
        sqlx::query_scalar("SELECT id FROM company_flywheel_selection_slates WHERE company_id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let candidates: Vec<(Uuid, i16, bool)> = sqlx::query_as(
        "SELECT task_id,rank,selected FROM company_flywheel_selection_slate_candidates WHERE company_id=$1 ORDER BY rank",
    )
    .bind(company_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(candidates, vec![(high, 1, false), (low, 2, true)]);
    let counts: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM company_flywheel_selection_slates WHERE company_id=$1),(SELECT count(*) FROM company_flywheel_selection_slate_candidates WHERE company_id=$1)",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(counts, (1, 2), "exact replay must not duplicate a slate");

    assert!(
        sqlx::query(
            "UPDATE company_flywheel_selection_slate_candidates SET score=0 WHERE company_id=$1",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .is_err()
    );
    assert!(
        sqlx::query(
            r#"INSERT INTO company_flywheel_selection_slate_candidates
           (company_id,slate_id,task_id,rank,selected,score,score_components,
            score_components_digest,required_skills,matched_skills,capability_fit,
            evidence_status,selector_version,evaluated_at)
           SELECT company_id,slate_id,task_id,3,false,score,score_components,
                  score_components_digest,required_skills,matched_skills,capability_fit,
                  evidence_status,selector_version,evaluated_at
           FROM company_flywheel_selection_slate_candidates
           WHERE company_id=$1 LIMIT 1"#,
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .is_err(),
        "sealed slates must reject later candidate appends"
    );

    let decision_score: i64 = sqlx::query_scalar(
        "SELECT score FROM company_flywheel_selection_decisions WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let (status, report) = get_report(state, company_id).await;
    assert_eq!(status, StatusCode::OK, "{report}");
    assert_eq!(report["explorationEnabled"], false);
    assert_eq!(report["changesSelectorScore"], false);
    assert_eq!(report["changesAdmission"], false);
    assert_eq!(report["windows"][0]["decisionSlates"], 1);
    assert_eq!(report["windows"][0]["candidateExposures"], 2);
    assert_eq!(
        report["windows"][0]["counterfactualShadow"]["label"],
        "estimated_score_regret_not_observed_outcome_regret"
    );
    assert_eq!(
        report["windows"][0]["counterfactualShadow"]["observed"],
        false
    );
    assert!(
        report["windows"][0]["counterfactualShadow"]["averageTopVsSelectedScoreRegret"]
            .as_f64()
            .unwrap()
            > 0.0
    );
    let unchanged_score: i64 = sqlx::query_scalar(
        "SELECT score FROM company_flywheel_selection_decisions WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let unchanged_state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
        .bind(low)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(unchanged_score, decision_score);
    assert_eq!(unchanged_state, "open");
    assert!(
        sqlx::query("UPDATE company_flywheel_selection_slates SET selected_rank=1 WHERE id=$1")
            .bind(slate_id)
            .execute(&pool)
            .await
            .is_err()
    );
}

mod integrity;
