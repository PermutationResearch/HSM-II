use axum::body::{to_bytes, Body};
use axum::http::{header, Request, StatusCode};
use company_os_core::decision_episode::{
    DecisionAlternative, ExpectedOutcome, OpenDecision, OutcomeDirection,
};
use company_os_core::decision_episode_store::{
    DecisionEpisodeRepository, PostgresDecisionEpisodeRepository,
};
use company_os_core::improvement_episode::{
    ImprovementBudget, ImprovementEpisodeRoot, ProtectedEvaluator,
};
use company_os_core::improvement_episode_store::PostgresImprovementEpisodeRepository;
use hyper_stigmergy::company_os::work_package_governance::{
    hash_principal_token, PRINCIPAL_TOKEN_HEADER,
};
use hyper_stigmergy::console::{console_router, ConsoleState};
use serde_json::{json, Value};
use tower::ServiceExt;
use uuid::Uuid;

/// Now, at the microsecond precision PostgreSQL stores. Linux clocks return
/// nanoseconds, and an episode's document must equal its stored columns.
fn stored_now() -> chrono::DateTime<chrono::Utc> {
    chrono::SubsecRound::trunc_subsecs(chrono::Utc::now(), 6)
}

#[sqlx::test(migrations = "./migrations")]
async fn qualified_learning_influences_a_recommendation_and_unqualified_learning_is_refused(
    pool: sqlx::PgPool,
) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES($1,'Learning Consumer HTTP') RETURNING id",
    )
    .bind(format!("learning-consumer-http-{}", Uuid::new_v4()))
    .fetch_one(&pool)
    .await
    .unwrap();
    let owner = "learning-consumer-owner";
    let owner_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) \
         VALUES($1,$2,'owner','active') RETURNING id",
    )
    .bind(company_id)
    .bind(owner)
    .fetch_one(&pool)
    .await
    .unwrap();
    let principal_token = format!("hsm_pt_learning_{}", Uuid::new_v4());
    sqlx::query(
        r#"INSERT INTO company_principal_tokens
           (company_id,principal,token_hash,status,created_by,principal_kind,principal_id)
           VALUES($1,$2,$3,'active','test','company_agent',$4)"#,
    )
    .bind(company_id)
    .bind(owner)
    .bind(hash_principal_token(&principal_token))
    .bind(owner_id)
    .execute(&pool)
    .await
    .unwrap();

    let source_decision_id = Uuid::new_v4();
    let outcome_id = Uuid::new_v4();
    let proposal_id = Uuid::new_v4();
    let improvement_id = Uuid::new_v4();
    let opened_at = stored_now() - chrono::Duration::hours(4);
    let proposed_at = opened_at + chrono::Duration::hours(2);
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
           VALUES($1,$2,'learning-source','person:operator',$3,$4,$5,$5)"#,
    )
    .bind(company_id)
    .bind(source_decision_id)
    .bind(json!({
        "episode_id": source_decision_id,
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
    .bind(source_decision_id)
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
    .bind(source_decision_id)
    .bind(json!({
        "kind":"learning_proposed",
        "body":{
            "proposal_id":proposal_id,
            "target_policy_ref":"policy:capacity.v2",
            "hypothesis":"Renewal-risk context reduces allocation exceptions.",
            "change_summary":"Add renewal-risk context to capacity allocation.",
            "proposed_at":proposed_at
        }
    }))
    .bind(&outcome_hash)
    .bind(&learning_hash)
    .execute(&mut *seed)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO self_improvement_proposals \
         (id,company_id,target_surface,patch_kind) \
         VALUES($1,$2,'policy:capacity','instruction_patch')",
    )
    .bind(proposal_id)
    .bind(company_id)
    .execute(&mut *seed)
    .await
    .unwrap();
    PostgresImprovementEpisodeRepository::create_tx(
        &mut seed,
        "capacity:qualified-learning",
        ImprovementEpisodeRoot {
            episode_id: improvement_id,
            company_id,
            source_decision_episode_id: source_decision_id,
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
            opened_by: owner.into(),
            opened_at: proposed_at + chrono::Duration::minutes(1),
        },
    )
    .await
    .unwrap();
    let eval_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO si_eval_runs(id,company_id,proposal_id,stage,result,passed) \
         VALUES($1,$2,$3,'candidate_effect','{}',true)",
    )
    .bind(eval_id)
    .bind(company_id)
    .bind(proposal_id)
    .execute(&mut *seed)
    .await
    .unwrap();
    PostgresImprovementEpisodeRepository::bind_evaluation_tx(
        &mut seed,
        company_id,
        improvement_id,
        eval_id,
        "person:independent-verifier",
    )
    .await
    .unwrap();
    let skill_id = Uuid::new_v4();
    let promotion_id = Uuid::new_v4();
    let trace_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_run_traces(company_id,actor,prompt_hash,outcome) \
         VALUES($1,'worker','learning-consumer-source','success') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&mut *seed)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO company_skills(id,company_id,slug,name,description,body,skill_path,source) \
         VALUES($1,$2,'capacity-policy-delta','Capacity policy delta', \
                'Qualified capacity delta','Apply renewal-risk context', \
                'skills/capacity-policy-delta/SKILL.md','test')",
    )
    .bind(skill_id)
    .bind(company_id)
    .execute(&mut *seed)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO trace_skill_promotions
           (id,company_id,trace_id,proposed_skill_slug,proposed_body,
            self_improvement_proposal_id,status,verifier,verified_at,promoted_skill_id)
           VALUES($1,$2,$3,'capacity-policy-delta','Apply renewal-risk context',
                  $4,'promoted','person:independent-verifier',clock_timestamp(),$5)"#,
    )
    .bind(promotion_id)
    .bind(company_id)
    .bind(trace_id)
    .bind(proposal_id)
    .bind(skill_id)
    .execute(&mut *seed)
    .await
    .unwrap();
    PostgresImprovementEpisodeRepository::bind_promotion_tx(
        &mut seed,
        company_id,
        improvement_id,
        promotion_id,
        owner,
    )
    .await
    .unwrap();
    let exposure_run_id = Uuid::new_v4();
    let source_run_id = Uuid::new_v4();
    let apply_id = Uuid::new_v4();
    let cycle_id = Uuid::new_v4();
    for run_id in [source_run_id, exposure_run_id] {
        sqlx::query("INSERT INTO agent_runs_stored(id,company_id) VALUES($1,$2)")
            .bind(run_id)
            .bind(company_id)
            .execute(&mut *seed)
            .await
            .unwrap();
    }
    let exposure_trace_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_run_traces(company_id,actor,prompt_hash,outcome) \
         VALUES($1,'worker','learning-consumer-exposure','success') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&mut *seed)
    .await
    .unwrap();
    let failure_id: Uuid = sqlx::query_scalar(
        "INSERT INTO run_failure_events(company_id,source,failure_class,evidence) \
         VALUES($1,'test','decision_quality','{}') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&mut *seed)
    .await
    .unwrap();
    let ratchet_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_quality_ratchet \
         (company_id,metric,higher_is_better,bound_value,direction,established_by,dataset_content_hash) \
         VALUES($1,'mean_score',true,0.8,'establish','test',$2) RETURNING id",
    )
    .bind(company_id)
    .bind("3".repeat(64))
    .fetch_one(&mut *seed)
    .await
    .unwrap();
    sqlx::query("INSERT INTO self_improvement_applies(id,company_id,proposal_id) VALUES($1,$2,$3)")
        .bind(apply_id)
        .bind(company_id)
        .bind(proposal_id)
        .execute(&mut *seed)
        .await
        .unwrap();
    let mut receipt_ids = Vec::new();
    for index in 0..6 {
        let receipt_id: Uuid = sqlx::query_scalar(
            "INSERT INTO governance_events_stored \
             (company_id,actor,action,subject_type,subject_id,payload) \
             VALUES($1,'test','learning_consumer_fixture','observed_si_cycle',$2,'{}') \
             RETURNING id",
        )
        .bind(company_id)
        .bind(format!("{cycle_id}:{index}"))
        .fetch_one(&mut *seed)
        .await
        .unwrap();
        receipt_ids.push(receipt_id);
    }
    sqlx::query(
        r#"INSERT INTO company_observed_si_cycles
           (id,company_id,source_run_id,source_trace_id,failure_event_id,
            proposal_id,eval_run_id,ratchet_id,promotion_id,promoted_skill_id,
            exposure_run_id,exposure_trace_id,exposure_receipt_id,outcome_apply_id,
            proposal_receipt_id,eval_receipt_id,ratchet_receipt_id,
            promotion_receipt_id,outcome_receipt_id,finalization_receipt_id,
            evidence,evidence_digest)
           VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,
                  $15,$16,$17,$18,$19,$20,'{}',$21)"#,
    )
    .bind(cycle_id)
    .bind(company_id)
    .bind(source_run_id)
    .bind(trace_id)
    .bind(failure_id)
    .bind(proposal_id)
    .bind(eval_id)
    .bind(ratchet_id)
    .bind(promotion_id)
    .bind(skill_id)
    .bind(exposure_run_id)
    .bind(exposure_trace_id)
    .bind(receipt_ids[0])
    .bind(apply_id)
    .bind(receipt_ids[1])
    .bind(receipt_ids[2])
    .bind(receipt_ids[3])
    .bind(receipt_ids[4])
    .bind(receipt_ids[5])
    .bind(receipt_ids[0])
    .bind("f".repeat(64))
    .execute(&mut *seed)
    .await
    .unwrap();
    let successor = PostgresImprovementEpisodeRepository::bind_successor_tx(
        &mut seed,
        company_id,
        improvement_id,
        cycle_id,
        owner,
    )
    .await
    .unwrap();
    seed.commit().await.unwrap();

    let decision_repository = PostgresDecisionEpisodeRepository::new(pool.clone());
    let consumer_episode_id = Uuid::new_v4();
    let consumer_opened_at = stored_now();
    decision_repository
        .create(
            "capacity:consumer-http",
            open_decision(company_id, consumer_episode_id, owner, consumer_opened_at),
        )
        .await
        .unwrap();
    let refused_episode_id = Uuid::new_v4();
    decision_repository
        .create(
            "capacity:consumer-http-refusal",
            open_decision(company_id, refused_episode_id, owner, consumer_opened_at),
        )
        .await
        .unwrap();

    let transport_token = format!("transport-{}", Uuid::new_v4());
    std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", &transport_token);
    let app = console_router(ConsoleState::new(
        "/tmp/decision-learning-consumer-http".into(),
        Some(pool.clone()),
    ));
    let qualified_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!(
                    "/api/company/companies/{company_id}/decision-learnings/qualified"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {transport_token}"))
                .header(PRINCIPAL_TOKEN_HEADER, &principal_token)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(qualified_response.status(), StatusCode::OK);
    let qualified_body: Value = serde_json::from_slice(
        &to_bytes(qualified_response.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(qualified_body["learnings"].as_array().unwrap().len(), 1);
    assert_eq!(
        qualified_body["learnings"][0]["improvement_episode_id"],
        improvement_id.to_string()
    );
    assert_eq!(
        qualified_body["learnings"][0]["change_summary"],
        "Add renewal-risk context to capacity allocation."
    );

    let recommendation = recommendation_payload(consumer_opened_at, improvement_id);
    let accepted = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/company/companies/{company_id}/decision-episodes/{consumer_episode_id}/commands"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {transport_token}"))
                .header(PRINCIPAL_TOKEN_HEADER, &principal_token)
                .header("Idempotency-Key", "qualified-learning-recommendation")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(recommendation.to_string()))
                .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(accepted.status(), StatusCode::OK);
    let decision_read = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!(
                    "/api/company/companies/{company_id}/decision-episodes/{consumer_episode_id}"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {transport_token}"))
                .header(PRINCIPAL_TOKEN_HEADER, &principal_token)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(decision_read.status(), StatusCode::OK);
    let decision_body: Value = serde_json::from_slice(
        &to_bytes(decision_read.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        decision_body["learning_influences"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        decision_body["learning_influences"][0]["improvement_episode_id"],
        improvement_id.to_string()
    );
    assert_eq!(
        decision_body["learning_influences"][0]["recommendation_sequence"],
        1
    );
    let story_read = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!(
                    "/api/company/companies/{company_id}/decision-episodes/{consumer_episode_id}/story"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {transport_token}"))
                .header(PRINCIPAL_TOKEN_HEADER, &principal_token)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(story_read.status(), StatusCode::OK);
    let story_body: Value =
        serde_json::from_slice(&to_bytes(story_read.into_body(), usize::MAX).await.unwrap())
            .unwrap();
    assert_eq!(
        story_body["learning_influences"][0]["improvement_episode_id"],
        improvement_id.to_string()
    );

    let random_unqualified_id = Uuid::new_v4();
    let refused = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/company/companies/{company_id}/decision-episodes/{refused_episode_id}/commands"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {transport_token}"))
                .header(PRINCIPAL_TOKEN_HEADER, &principal_token)
                .header("Idempotency-Key", "unqualified-learning-recommendation")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    recommendation_payload(consumer_opened_at, random_unqualified_id).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    std::env::remove_var("HSM_COMPANY_API_BEARER_TOKEN");
    assert_eq!(refused.status(), StatusCode::UNPROCESSABLE_ENTITY);

    let influence: (Uuid, i64, Uuid, String) = sqlx::query_as(
        "SELECT improvement_episode_id,recommendation_sequence,successor_binding_id,successor_digest \
         FROM company_decision_learning_influences \
         WHERE company_id=$1 AND decision_episode_id=$2",
    )
    .bind(company_id)
    .bind(consumer_episode_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(influence.0, improvement_id);
    assert_eq!(influence.1, 1);
    assert_eq!(influence.2, successor.binding_id);
    assert_eq!(influence.3, successor.source_digest);
    let refused_events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_decision_episode_events \
         WHERE company_id=$1 AND episode_id=$2",
    )
    .bind(company_id)
    .bind(refused_episode_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(refused_events, 0);
    let refusal_payload: Value = sqlx::query_scalar(
        "SELECT payload FROM governance_events WHERE company_id=$1 \
         AND action='decision_learning_influence_refused' AND subject_id=$2",
    )
    .bind(company_id)
    .bind(refused_episode_id.to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(refusal_payload["code"], "unqualified_decision_learning");
    assert_eq!(
        refusal_payload["improvement_episode_ids"][0],
        random_unqualified_id.to_string()
    );
    let request_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM request_idempotency WHERE company_id=$1 \
         AND scope=$2 AND idempotency_key='unqualified-learning-recommendation'",
    )
    .bind(company_id)
    .bind(format!("decision_episode_command:{refused_episode_id}"))
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(request_count, 1);

    println!(
        "{}",
        json!({
            "qualified_learnings_returned": 1,
            "accepted_recommendation_sequence": influence.1,
            "exact_improvement_episode_attributed": influence.0,
            "successor_digest_attributed": influence.3,
            "unqualified_http_status": refused.status().as_u16(),
            "unqualified_recommendation_events_written": refused_events,
            "refusal_receipt_committed": true,
            "idempotency_record_committed": request_count
        })
    );
}

fn open_decision(
    company_id: Uuid,
    episode_id: Uuid,
    owner: &str,
    opened_at: chrono::DateTime<chrono::Utc>,
) -> OpenDecision {
    OpenDecision {
        episode_id,
        company_id,
        task_id: None,
        goal_id: None,
        dri_ref: owner.into(),
        opened_by: owner.into(),
        question: "Which policy should govern the next allocation?".into(),
        objective: "Reuse only qualified learning.".into(),
        expected_outcomes: vec![ExpectedOutcome {
            metric: "allocation_quality".into(),
            direction: OutcomeDirection::Increase,
            target: None,
            evaluation_note: "Compare against the prior allocation.".into(),
        }],
        alternatives: vec![
            DecisionAlternative {
                key: "current".into(),
                label: "Keep current policy".into(),
            },
            DecisionAlternative {
                key: "learned".into(),
                label: "Apply qualified policy delta".into(),
            },
        ],
        context_digest: format!("sha256:{}", "1".repeat(64)),
        policy_version: "capacity.v2".into(),
        policy_digest: format!("sha256:{}", "2".repeat(64)),
        outcome_horizon_at: opened_at + chrono::Duration::hours(1),
        opened_at,
    }
}

fn recommendation_payload(
    opened_at: chrono::DateTime<chrono::Utc>,
    improvement_episode_id: Uuid,
) -> Value {
    json!({
        "command": {
            "command": "record_recommendation",
            "body": {
                "option_key": "learned",
                "rationale": "Qualified successor evidence supports the policy delta.",
                "confidence": 0.86,
                "evidence_refs": [format!("improvement_episode:{improvement_episode_id}")],
                "recommended_at": opened_at + chrono::Duration::minutes(1)
            }
        },
        "learning_influence_episode_ids": [improvement_episode_id]
    })
}
