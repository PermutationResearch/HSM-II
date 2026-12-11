use super::*;

fn forged_v2(run_id: Uuid, task_id: Uuid) -> RuntimeEventV2 {
    let binding =
        super::super::super::host_model_binding::HostModelBinding::company_adopted_fallback(
            "ollama/qwen2.5:1.5b",
        )
        .unwrap();
    serde_json::from_value(json!({
        "schema":super::super::super::runtime_event::RUNTIME_EVENT_SCHEMA_V2,
        "event_id":Uuid::new_v4(),"run_id":run_id,"task_id":task_id,
        "sequence":1,"ts_ms":1,"event_kind":"coding_worker_prompt_supplied",
        "status":"ok","host_model_binding":binding,"payload":{},
    }))
    .unwrap()
}

#[test]
fn runtime_v2_cannot_project_a_host_delivery_event() {
    let event = forged_v2(Uuid::new_v4(), Uuid::new_v4());
    event.validate().unwrap();
    assert_eq!(
        append_body_from_runtime_event(&event).unwrap_err(),
        "host_only_execution_event"
    );
}

async fn assert_refusal_recorded(pool: &PgPool, company_id: Uuid, task_id: Uuid, run_id: Uuid) {
    let payloads: Vec<SqlxJson<Value>> = sqlx::query_scalar(
        "SELECT payload FROM task_events WHERE company_id=$1 AND task_id=$2 AND event_type='dispatch_refused'",
    ).bind(company_id).bind(task_id).fetch_all(pool).await.unwrap();
    assert_eq!(payloads.len(), 1);
    assert_eq!(payloads[0].0["reason"], "host_only_execution_event");
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM run_execution_events WHERE run_id=$1")
            .bind(run_id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(count, 0);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn legacy_run_event_ingress_refuses_forged_delivery(pool: PgPool) {
    let (company_id, task_id, run_id) = seed_run(&pool, "forged-delivery-v1").await;
    let (headers, admission) = seed_event_admission(&pool, company_id, "caller").await;
    let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));
    let mut body = test_body(0);
    body.event_type = "coding_worker_prompt_supplied".into();
    let (status, Json(refusal)) = append_run_event(
        State(state),
        Path((company_id, run_id)),
        headers,
        Extension(admission),
        Json(body),
    )
    .await
    .unwrap_err();
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(refusal["error"], "host_only_execution_event");
    assert_refusal_recorded(&pool, company_id, task_id, run_id).await;
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn runtime_v2_ingress_refuses_forged_delivery(pool: PgPool) {
    let (company_id, task_id, run_id) = seed_run(&pool, "forged-delivery-v2").await;
    let (headers, admission) = seed_event_admission(&pool, company_id, "caller").await;
    let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));
    let (status, Json(refusal)) = append_runtime_event_http(
        State(state),
        Path((company_id, run_id)),
        headers,
        Extension(admission),
        Json(forged_v2(run_id, task_id)),
    )
    .await
    .unwrap_err();
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(refusal["error"], "host_only_execution_event");
    assert_refusal_recorded(&pool, company_id, task_id, run_id).await;
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn run_event_store_cannot_insert_reserved_delivery_names(pool: PgPool) {
    let (company_id, task_id, run_id) = seed_run(&pool, "forged-delivery-store").await;
    let mut body = test_body(0);
    body.event_type = "coding_worker_prompt_supplied".into();
    let error = append(&pool, run_id, company_id, Some(task_id), &body)
        .await
        .err()
        .expect("reserved delivery must be rejected");
    assert!(error.to_string().contains("host_only_execution_event"));
    let next = append(&pool, run_id, company_id, Some(task_id), &test_body(1))
        .await
        .unwrap();
    assert_eq!(
        next.event_seq, 1,
        "rejected delivery must not consume a run event sequence"
    );
}
