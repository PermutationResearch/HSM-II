//! Deleting a task's AgentChat conversation removes the memory it wrote; a
//! memory that is one side of an unresolved contradiction waits for a human
//! resolution instead of taking the contradiction with it.
use super::*;

async fn conversation_memory(pool: &PgPool, company_id: Uuid, task_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO company_memory_entries(company_id,scope,title,body,source,tags)
         VALUES($1,'shared','chat summary','Alice owns billing','agent_chat_compaction',ARRAY[$2])
         RETURNING id",
    )
    .bind(company_id)
    .bind(format!("task:{task_id}"))
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn delete_conversation(
    state: ConsoleState,
    task_id: Uuid,
    headers: &HeaderMap,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(Method::DELETE)
        .uri(format!("/api/company/tasks/{task_id}/conversation"))
        .body(Body::empty())
        .unwrap();
    for (name, value) in headers.iter() {
        request.headers_mut().insert(name, value.clone());
    }
    let response = router().with_state(state).oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1_000_000).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn memory_exists(pool: &PgPool, memory_id: Uuid) -> bool {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM company_memory_entries WHERE id=$1)")
        .bind(memory_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn conversation_delete_waits_while_its_memory_is_contested(pool: PgPool) {
    let (company_id, task_id) = test_company_and_task(&pool, "conversation-contested").await;
    let headers = governed_task_headers(&pool, company_id, "chat-owner").await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-conversation-contested"),
        Some(pool.clone()),
    );
    let summary = conversation_memory(&pool, company_id, task_id).await;
    let rival: Uuid = sqlx::query_scalar(
        "INSERT INTO company_memory_entries(company_id,scope,title,body)
         VALUES($1,'shared','billing owner','Bob owns billing') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO memory_edges(company_id,from_memory_id,to_memory_id,relation_type)
         VALUES($1,$2,$3,'contradicts')",
    )
    .bind(company_id)
    .bind(rival)
    .bind(summary)
    .execute(&pool)
    .await
    .unwrap();

    let (status, payload) = delete_conversation(state.clone(), task_id, &headers).await;
    assert_eq!(status, StatusCode::CONFLICT, "{payload}");
    assert_eq!(payload["reason_code"], "memory_contradiction_unresolved");
    assert!(
        memory_exists(&pool, summary).await,
        "the contested memory is kept"
    );
    let refused: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM governance_events
                        WHERE company_id=$1 AND action='task_conversation_delete_refused')",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(refused, "the refusal leaves a receipt");

    // Once a reviewer has resolved the pair, the conversation can go.
    sqlx::query(
        "UPDATE memory_edges SET metadata = metadata || '{\"resolution\":\"compatible\"}'
         WHERE company_id=$1 AND relation_type='contradicts'",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .unwrap();
    let (status, payload) = delete_conversation(state, task_id, &headers).await;
    assert_eq!(status, StatusCode::OK, "{payload}");
    assert!(!memory_exists(&pool, summary).await);
}
