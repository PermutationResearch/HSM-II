use std::sync::{Arc, Mutex};

use axum::{routing::post, Json, Router};
use serde_json::{json, Value};
use sqlx::PgPool;
use tokio::net::TcpListener;
use uuid::Uuid;

use super::{
    evaluate_candidate_effect_with_client, replay_proposal_core_tx,
    replay_proposal_core_with_client,
};

async fn seed_replay_fixture(pool: &PgPool, slug: &str, with_shadow_case: bool) -> (Uuid, Uuid) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .unwrap();
    let failure_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO run_failure_events(company_id,failure_class,evidence,created_at)
           VALUES($1,'format_error','{"summary":"missing verdict"}'::jsonb,now()-interval '1 minute')
           RETURNING id"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let trace_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_run_traces
           (company_id,actor,prompt_hash,outcome,failure_class,total_turns,total_tool_calls,trace_complete)
           VALUES($1,'test',$2,'error','format_error',1,0,true) RETURNING id"#,
    )
    .bind(company_id)
    .bind("a".repeat(64))
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO agent_run_trace_steps(trace_id,turn,step_kind,output)
           VALUES($1,1,'llm_call','"clean stored output"'::jsonb)"#,
    )
    .bind(trace_id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO si_check_functions
           (company_id,failure_class,invariant_name,description,check_body,check_kind,applies_to,severity)
           VALUES($1,'format_error','stored-output-safe','test','forbidden','must_not_contain','output','fail')"#,
    )
    .bind(company_id)
    .execute(pool)
    .await
    .unwrap();
    if with_shadow_case {
        sqlx::query(
            r#"INSERT INTO company_eval_packs
               (company_id,label,persona,prompt,scorer,kpis,threshold,weight)
               VALUES($1,'release-verdict','ops','Return PASS when release is safe.',
                      'answer_keywords','{"answer_keywords":["pass"]}'::jsonb,1.0,1.0)"#,
        )
        .bind(company_id)
        .execute(pool)
        .await
        .unwrap();
    }
    let proposal_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO self_improvement_proposals
           (company_id,failure_event_id,target_surface,patch_kind,proposed_patch,rationale,status,auto_apply_eligible)
           VALUES($1,$2,'prompt_instruction','format_contract',
                  '{"rule":"Return the required release verdict."}'::jsonb,
                  'test candidate','proposed',true) RETURNING id"#,
    )
    .bind(company_id)
    .bind(failure_id)
    .fetch_one(pool)
    .await
    .unwrap();
    (company_id, proposal_id)
}

async fn shadow_client() -> (crate::llm::LlmClient, Arc<Mutex<Vec<Value>>>) {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&requests);
    let app = Router::new().route(
        "/v1/chat/completions",
        post(move |Json(body): Json<Value>| {
            let captured = Arc::clone(&captured);
            async move {
                captured.lock().unwrap().push(body.clone());
                let system = body["messages"][0]["content"].as_str().unwrap_or("");
                let content = if system.contains("Return the required release verdict.") {
                    "PASS"
                } else {
                    "UNSAFE"
                };
                Json(json!({
                    "model":"test-model",
                    "choices":[{"message":{"role":"assistant","content":content}}],
                    "usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}
                }))
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (
        crate::llm::LlmClient::openai_compatible_for_test(base_url),
        requests,
    )
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn replay_persists_exact_candidate_effect_and_requires_it_to_pass(pool: PgPool) {
    let (company_id, proposal_id) = seed_replay_fixture(&pool, "si-shadow-effect", true).await;
    let (client, requests) = shadow_client().await;

    let result = replay_proposal_core_with_client(&pool, company_id, proposal_id, &client)
        .await
        .expect("replay");

    assert_eq!(result["status"], "replay_passed");
    assert_eq!(result["report"]["candidate_effect"]["evaluated"], true);
    assert_eq!(result["report"]["candidate_effect"]["passed"], true);
    assert_eq!(
        result["report"]["candidate_effect"]["raw_outputs_omitted"],
        false
    );
    assert_eq!(
        requests.lock().unwrap().len(),
        6,
        "three paired shadow runs"
    );
    let persisted: (bool, Value) = sqlx::query_as(
        r#"SELECT passed,result FROM si_eval_runs
           WHERE proposal_id=$1 AND stage='candidate_effect'
           ORDER BY created_at DESC LIMIT 1"#,
    )
    .bind(proposal_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(persisted.0);
    assert_eq!(persisted.1["candidate_digest"].as_str().unwrap().len(), 64);
    let evidence = super::candidate_effect::replay::verify_report(
        &persisted.1,
        persisted.1["candidate_digest"].as_str().unwrap(),
    )
    .expect("persisted output bytes replay without another model");
    assert_eq!(evidence.fixture.candidate[0].output, "PASS");
    let error = sqlx::query(
        "UPDATE si_eval_runs SET passed=false WHERE proposal_id=$1 AND stage='candidate_effect'",
    )
    .bind(proposal_id)
    .execute(&pool)
    .await
    .expect_err("settled evaluation is immutable");
    assert!(error.to_string().contains("append-only"), "{error}");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn replay_fails_closed_when_no_executable_shadow_cases_exist(pool: PgPool) {
    let (company_id, proposal_id) = seed_replay_fixture(&pool, "si-shadow-no-cases", false).await;
    let (client, requests) = shadow_client().await;

    let result = replay_proposal_core_with_client(&pool, company_id, proposal_id, &client)
        .await
        .expect("replay persists a failed gate");

    assert_eq!(result["status"], "replay_failed");
    assert_eq!(result["report"]["candidate_effect"]["evaluated"], false);
    assert_eq!(result["report"]["candidate_effect"]["passed"], false);
    assert_eq!(
        result["report"]["candidate_effect"]["reason"],
        "no_executable_answer_keyword_cases"
    );
    assert!(requests.lock().unwrap().is_empty());
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn replay_finalization_refuses_candidate_bytes_changed_after_execution(pool: PgPool) {
    let (company_id, proposal_id) =
        seed_replay_fixture(&pool, "si-shadow-candidate-drift", true).await;
    let (client, _) = shadow_client().await;
    let report = evaluate_candidate_effect_with_client(&pool, company_id, proposal_id, &client)
        .await
        .unwrap();
    sqlx::query(
        r#"UPDATE self_improvement_proposals
           SET proposed_patch='{"rule":"Different rule after execution."}'::jsonb
           WHERE id=$1"#,
    )
    .bind(proposal_id)
    .execute(&pool)
    .await
    .unwrap();

    let mut tx = pool.begin().await.unwrap();
    let result = replay_proposal_core_tx(&mut tx, company_id, proposal_id, report)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    assert_eq!(result["status"], "replay_failed");
    assert_eq!(
        result["report"]["candidate_effect"]["reason"],
        "candidate_changed_after_shadow_execution"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn replay_finalization_refuses_eval_dataset_changed_after_execution(pool: PgPool) {
    let (company_id, proposal_id) =
        seed_replay_fixture(&pool, "si-shadow-dataset-drift", true).await;
    let (client, _) = shadow_client().await;
    let report = evaluate_candidate_effect_with_client(&pool, company_id, proposal_id, &client)
        .await
        .unwrap();
    sqlx::query("UPDATE company_eval_packs SET prompt=prompt || ' changed' WHERE company_id=$1")
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();

    let mut tx = pool.begin().await.unwrap();
    let result = replay_proposal_core_tx(&mut tx, company_id, proposal_id, report)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    assert_eq!(result["status"], "replay_failed");
    assert_eq!(
        result["report"]["candidate_effect"]["reason"],
        "eval_dataset_changed_after_shadow_execution"
    );
}
