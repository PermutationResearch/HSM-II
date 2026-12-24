use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use company_os_core::improvement_episode::{
    ImprovementBudget, ImprovementEpisodeRoot, ProtectedEvaluator,
};
use company_os_core::improvement_episode_store::PostgresImprovementEpisodeRepository;
use hyper_stigmergy::company_os::work_package_governance::{
    hash_principal_token, PRINCIPAL_TOKEN_HEADER,
};
use hyper_stigmergy::console::{console_router, ConsoleState};
use serde_json::json;
use tower::ServiceExt;
use uuid::Uuid;

/// Now, at the microsecond precision PostgreSQL stores. Linux clocks return
/// nanoseconds, and an episode's document must equal its stored columns.
fn stored_now() -> chrono::DateTime<chrono::Utc> {
    chrono::SubsecRound::trunc_subsecs(chrono::Utc::now(), 6)
}

#[sqlx::test(migrations = "./migrations")]
async fn invalid_canonical_evaluation_commits_a_reason_coded_refusal(pool: sqlx::PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES($1,'Improvement HTTP') RETURNING id",
    )
    .bind(format!("improvement-http-{}", Uuid::new_v4()))
    .fetch_one(&pool)
    .await
    .unwrap();
    let owner_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) \
         VALUES($1,'improvement-owner','owner','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let principal_token = format!("hsm_pt_improvement_{}", Uuid::new_v4());
    sqlx::query(
        r#"INSERT INTO company_principal_tokens
           (company_id,principal,token_hash,status,created_by,principal_kind,principal_id)
           VALUES($1,'improvement-owner',$2,'active','test','company_agent',$3)"#,
    )
    .bind(company_id)
    .bind(hash_principal_token(&principal_token))
    .bind(owner_id)
    .execute(&pool)
    .await
    .unwrap();

    let decision_episode_id = Uuid::new_v4();
    let outcome_id = Uuid::new_v4();
    let proposal_id = Uuid::new_v4();
    let other_proposal_id = Uuid::new_v4();
    let other_eval_id = Uuid::new_v4();
    let improvement_id = Uuid::new_v4();
    let opened_at = stored_now() - chrono::Duration::hours(2);
    let proposed_at = opened_at + chrono::Duration::hours(1);
    let outcome_hash = format!("sha256:{}", "b".repeat(64));
    let learning_hash = format!("sha256:{}", "c".repeat(64));
    let mut seed = pool.begin().await.unwrap();
    sqlx::query("SELECT set_config('app.current_company_id',$1,true)")
        .bind(company_id.to_string())
        .execute(&mut *seed)
        .await
        .unwrap();
    sqlx::query(
        r#"INSERT INTO company_decision_episodes
           (company_id,id,decision_key,dri_ref,open_document,open_digest,
            outcome_horizon_at,opened_at)
           VALUES($1,$2,'improvement-http-source','person:operator',$3,$4,$5,$5)"#,
    )
    .bind(company_id)
    .bind(decision_episode_id)
    .bind(json!({
        "episode_id": decision_episode_id,
        "company_id": company_id,
        "task_id": null,
        "goal_id": null,
        "dri_ref": "person:operator",
        "opened_at": opened_at,
        "outcome_horizon_at": opened_at
    }))
    .bind(format!("sha256:{}", "a".repeat(64)))
    .bind(opened_at)
    .execute(&mut *seed)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO company_decision_episode_events
           (company_id,episode_id,sequence,event_kind,event_document,event_hash)
           VALUES($1,$2,1,'outcome_observed',$3,$4)"#,
    )
    .bind(company_id)
    .bind(decision_episode_id)
    .bind(json!({
        "kind":"outcome_observed",
        "body":{"observation_id":outcome_id,"status":"mature"}
    }))
    .bind(&outcome_hash)
    .execute(&mut *seed)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO company_decision_episode_events
           (company_id,episode_id,sequence,event_kind,event_document,
            previous_event_hash,event_hash)
           VALUES($1,$2,2,'learning_proposed',$3,$4,$5)"#,
    )
    .bind(company_id)
    .bind(decision_episode_id)
    .bind(json!({
        "kind":"learning_proposed",
        "body":{"proposal_id":proposal_id,"proposed_at":proposed_at}
    }))
    .bind(&outcome_hash)
    .bind(&learning_hash)
    .execute(&mut *seed)
    .await
    .unwrap();
    for proposal in [proposal_id, other_proposal_id] {
        sqlx::query(
            "INSERT INTO self_improvement_proposals \
             (id,company_id,target_surface,patch_kind) \
             VALUES($1,$2,'policy:capacity','instruction_patch')",
        )
        .bind(proposal)
        .bind(company_id)
        .execute(&mut *seed)
        .await
        .unwrap();
    }
    PostgresImprovementEpisodeRepository::create_tx(
        &mut seed,
        "capacity:refusal-receipt",
        ImprovementEpisodeRoot {
            episode_id: improvement_id,
            company_id,
            source_decision_episode_id: decision_episode_id,
            source_outcome_observation_id: outcome_id,
            learning_proposal_id: proposal_id,
            evaluator: ProtectedEvaluator {
                evaluator_ref: "eval-pack:capacity".into(),
                evaluator_version: "1".into(),
                evaluator_digest: format!("sha256:{}", "d".repeat(64)),
            },
            budget: ImprovementBudget {
                max_trials: 3,
                max_spend_microunits: 100_000,
            },
            opened_by: "person:operator".into(),
            opened_at: proposed_at + chrono::Duration::minutes(1),
        },
    )
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO si_eval_runs(id,company_id,proposal_id,stage,result,passed) \
         VALUES($1,$2,$3,'candidate_effect','{}',true)",
    )
    .bind(other_eval_id)
    .bind(company_id)
    .bind(other_proposal_id)
    .execute(&mut *seed)
    .await
    .unwrap();
    seed.commit().await.unwrap();

    let transport_token = format!("transport-{}", Uuid::new_v4());
    std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", &transport_token);
    let response = console_router(ConsoleState::new(
        "/tmp/improvement-http".into(),
        Some(pool.clone()),
    ))
    .oneshot(
        Request::builder()
            .method("POST")
            .uri(format!(
                "/api/company/companies/{company_id}/improvement-episodes/{improvement_id}/evaluations"
            ))
            .header(header::AUTHORIZATION, format!("Bearer {transport_token}"))
            .header(PRINCIPAL_TOKEN_HEADER, &principal_token)
            .header("Idempotency-Key", "invalid-canonical-evaluation-1")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({"source_eval_run_id":other_eval_id}).to_string(),
            ))
            .unwrap(),
    )
    .await
    .unwrap();
    std::env::remove_var("HSM_COMPANY_API_BEARER_TOKEN");
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);

    let payload: serde_json::Value = sqlx::query_scalar(
        "SELECT payload FROM governance_events WHERE company_id=$1 \
         AND action='improvement_evaluation_binding_refused' AND subject_id=$2",
    )
    .bind(company_id)
    .bind(improvement_id.to_string())
    .fetch_one(&pool)
    .await
    .expect("committed refusal receipt proves the request transaction remained usable");
    assert_eq!(payload["code"], "canonical_evaluation_unavailable");
    assert_eq!(payload["source_eval_run_id"], other_eval_id.to_string());
    let request_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM request_idempotency WHERE company_id=$1 \
         AND scope=$2 AND idempotency_key='invalid-canonical-evaluation-1'",
    )
    .bind(company_id)
    .bind(format!("improvement_evaluation:{improvement_id}"))
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(request_count, 1);
    let binding_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_improvement_evaluation_bindings \
         WHERE company_id=$1 AND episode_id=$2",
    )
    .bind(company_id)
    .bind(improvement_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(binding_count, 0);
    println!(
        "{}",
        json!({
            "http_status": response.status().as_u16(),
            "refusal_action": "improvement_evaluation_binding_refused",
            "refusal_code": payload["code"],
            "idempotency_records_committed": request_count,
            "invalid_bindings_written": binding_count
        })
    );
}
