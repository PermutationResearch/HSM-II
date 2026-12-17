//! HTTP coverage for contradiction marking and resolution, the reserved edge
//! metadata keys, and validity annotations on as-of search.
use super::*;
use axum::http::Request;
use tower::ServiceExt;

async fn company(pool: &PgPool, slug: &str) -> (ConsoleState, Uuid, HeaderMap) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .unwrap();
    let headers =
        super::super::delegation_posture_tests::delegated_headers(pool, company_id, slug).await;
    (
        ConsoleState::new(
            std::path::PathBuf::from("/tmp/memory-contradictions"),
            Some(pool.clone()),
        ),
        company_id,
        headers,
    )
}

async fn memory(pool: &PgPool, company_id: Uuid, body: &str, written_by: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO company_memory_entries(company_id,scope,title,body,written_by)
         VALUES($1,'shared','billing owner',$2,$3) RETURNING id",
    )
    .bind(company_id)
    .bind(body)
    .bind(written_by)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// The `contradicts` edge admission writes for a non-dominant conflicting claim.
async fn contradiction(pool: &PgPool, company_id: Uuid, newer: Uuid, older: Uuid) {
    sqlx::query(
        "INSERT INTO memory_edges(company_id,from_memory_id,to_memory_id,relation_type,metadata)
         VALUES($1,$2,$3,'contradicts','{\"source\":\"memory_admission\"}')",
    )
    .bind(company_id)
    .bind(newer)
    .bind(older)
    .execute(pool)
    .await
    .unwrap();
}

async fn call(
    state: ConsoleState,
    method: &str,
    uri: String,
    headers: HeaderMap,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(body.map_or_else(Body::empty, |body| Body::from(body.to_string())))
        .unwrap();
    for (name, value) in headers.iter() {
        request.headers_mut().insert(name, value.clone());
    }
    let response = super::super::router()
        .with_state(state)
        .oneshot(request)
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1_000_000)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn edge_metadata(pool: &PgPool, company_id: Uuid, from: Uuid, to: Uuid, kind: &str) -> Value {
    sqlx::query_scalar::<_, SqlxJson<Value>>(
        "SELECT metadata FROM memory_edges
         WHERE company_id=$1 AND from_memory_id=$2 AND to_memory_id=$3 AND relation_type=$4",
    )
    .bind(company_id)
    .bind(from)
    .bind(to)
    .bind(kind)
    .fetch_one(pool)
    .await
    .unwrap()
    .0
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn contested_claims_are_marked_in_recall_until_resolved_compatible(pool: PgPool) {
    let (state, company_id, headers) = company(&pool, "contradiction-compatible").await;
    super::super::memory_review::tests::attest_human(&pool, company_id).await;
    let older = memory(&pool, company_id, "Alice owns billing", "finance-agent").await;
    let newer = memory(&pool, company_id, "Bob owns billing", "sales-agent").await;
    contradiction(&pool, company_id, newer, older).await;

    let addon = fetch_shared_memory_addon(&pool, company_id).await.unwrap();
    assert!(
        addon.contains(&format!("contested_with=\"{older}\"")),
        "the recalled newer claim names the claim it conflicts with: {addon}"
    );

    let (status, payload) = call(
        state,
        "POST",
        format!("/api/company/companies/{company_id}/memory-contradictions/resolve"),
        headers,
        Some(json!({"memory_ids": [older, newer], "resolution": "compatible"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{payload}");
    let addon = fetch_shared_memory_addon(&pool, company_id).await.unwrap();
    assert!(
        !addon.contains("contested_with=\""),
        "a resolved contradiction is no longer marked: {addon}"
    );
    let metadata = edge_metadata(&pool, company_id, newer, older, "contradicts").await;
    assert_eq!(metadata["resolution"], "compatible");
    assert_eq!(metadata["resolved_by"], "memory-worker");
    let receipt: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM governance_events
                        WHERE company_id=$1 AND action='memory_contradiction_resolved')",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(receipt, "resolution leaves a governance receipt");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn supersede_resolution_ends_the_replaced_claim_at_the_change(pool: PgPool) {
    let (state, company_id, headers) = company(&pool, "contradiction-supersede").await;
    super::super::memory_review::tests::attest_human(&pool, company_id).await;
    let older = memory(&pool, company_id, "Alice owns billing", "finance-agent").await;
    let newer = memory(&pool, company_id, "Bob owns billing", "sales-agent").await;
    contradiction(&pool, company_id, newer, older).await;

    let (status, payload) = call(
        state,
        "POST",
        format!("/api/company/companies/{company_id}/memory-contradictions/resolve"),
        headers,
        Some(json!({
            "memory_ids": [newer, older],
            "resolution": "supersede",
            "keep_memory_id": newer,
            "supersession": {"kind": "change", "effective_at": "2026-10-01T00:00:00Z"},
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{payload}");
    let (is_latest, valid_to): (bool, Option<DateTime<Utc>>) = sqlx::query_as(
        "SELECT is_latest, valid_to FROM company_memory_entries WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(older)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(!is_latest, "the replaced claim is no longer current");
    assert_eq!(
        valid_to.map(|at| at.to_rfc3339()),
        Some("2026-10-01T00:00:00+00:00".to_string())
    );
    let supersedes = edge_metadata(&pool, company_id, newer, older, "supersedes").await;
    assert_eq!(supersedes["supersession"], "change");
    assert_eq!(supersedes["source"], "contradiction_resolution");
    let contradicts = edge_metadata(&pool, company_id, newer, older, "contradicts").await;
    assert_eq!(contradicts["resolution"], "superseded");
    assert_eq!(contradicts["kept_memory_id"], json!(newer.to_string()));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn agent_without_human_attestation_cannot_resolve(pool: PgPool) {
    let (state, company_id, headers) = company(&pool, "contradiction-agent").await;
    let older = memory(&pool, company_id, "Alice owns billing", "finance-agent").await;
    let newer = memory(&pool, company_id, "Bob owns billing", "sales-agent").await;
    contradiction(&pool, company_id, newer, older).await;

    let (status, payload) = call(
        state,
        "POST",
        format!("/api/company/companies/{company_id}/memory-contradictions/resolve"),
        headers,
        Some(json!({"memory_ids": [older, newer], "resolution": "compatible"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{payload}");
    let metadata = edge_metadata(&pool, company_id, newer, older, "contradicts").await;
    assert!(
        metadata.get("resolution").is_none(),
        "a refused resolution changes nothing: {metadata}"
    );
    let refusal: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM governance_events
                        WHERE company_id=$1 AND action='memory_contradiction_resolution_refused')",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(refusal, "a refused resolution leaves a receipt");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn edge_api_cannot_set_or_erase_reserved_metadata(pool: PgPool) {
    let (state, company_id, headers) = company(&pool, "contradiction-edge-api").await;
    let older = memory(&pool, company_id, "Alice owns billing", "finance-agent").await;
    let newer = memory(&pool, company_id, "Bob owns billing", "sales-agent").await;

    let (status, payload) = call(
        state.clone(),
        "POST",
        format!("/api/company/companies/{company_id}/memory/{newer}/edges"),
        headers.clone(),
        Some(json!({
            "to_memory_id": older,
            "relation_type": "supersedes",
            "metadata": {"supersession": "correction"},
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{payload}");

    contradiction(&pool, company_id, newer, older).await;
    sqlx::query(
        "UPDATE memory_edges SET metadata = metadata || '{\"resolution\":\"compatible\"}'
         WHERE company_id=$1 AND relation_type='contradicts'",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .unwrap();
    let (status, payload) = call(
        state,
        "POST",
        format!("/api/company/companies/{company_id}/memory/{newer}/edges"),
        headers,
        Some(json!({"to_memory_id": older, "relation_type": "contradicts", "metadata": {"note": "re-linked"}})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{payload}");
    let metadata = edge_metadata(&pool, company_id, newer, older, "contradicts").await;
    assert_eq!(metadata["note"], "re-linked", "caller metadata is replaced");
    assert_eq!(
        metadata["resolution"], "compatible",
        "a reviewer's resolution survives the upsert"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn as_of_search_labels_the_basis_of_each_hit(pool: PgPool) {
    let (state, company_id, headers) = company(&pool, "contradiction-as-of-basis").await;
    let older = memory(&pool, company_id, "former nebula owner", "finance-agent").await;
    let newer = memory(&pool, company_id, "current nebula owner", "finance-agent").await;
    sqlx::query("UPDATE company_memory_entries SET is_latest=false WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(older)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO memory_edges(company_id,from_memory_id,to_memory_id,relation_type,metadata)
         VALUES($1,$2,$3,'supersedes','{\"source\":\"memory_admission\"}')",
    )
    .bind(company_id)
    .bind(newer)
    .bind(older)
    .execute(&pool)
    .await
    .unwrap();
    // Backdate both rows so an instant between them exists: the former claim
    // was recorded two hours ago, its unspecified replacement one hour ago.
    sqlx::query(
        "UPDATE company_memory_entries_stored
            SET created_at = now() - CASE WHEN id=$2 THEN interval '2 hours' ELSE interval '1 hour' END
          WHERE company_id=$1 AND id IN ($2,$3)",
    )
    .bind(company_id)
    .bind(older)
    .bind(newer)
    .execute(&pool)
    .await
    .unwrap();

    let between = (Utc::now() - chrono::Duration::minutes(90))
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    let (status, payload) = call(
        state,
        "GET",
        format!("/api/company/companies/{company_id}/memory?valid_at={between}"),
        headers,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{payload}");
    let entries = payload["entries"].as_array().cloned().unwrap_or_default();
    let ids: Vec<&str> = entries.iter().filter_map(|e| e["id"].as_str()).collect();
    let expected = older.to_string();
    assert_eq!(
        ids,
        vec![expected.as_str()],
        "between the two recordings only the former claim held: {payload}"
    );
    assert_eq!(entries[0]["validity_basis"], "system_time_fallback");
    assert_eq!(entries[0]["contested_with"], json!([]));
}

async fn edge_exists(pool: &PgPool, edge_id: Uuid) -> bool {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM memory_edges WHERE id=$1)")
        .bind(edge_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn governance_event(pool: &PgPool, company_id: Uuid, action: &str) -> bool {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM governance_events WHERE company_id=$1 AND action=$2)",
    )
    .bind(company_id)
    .bind(action)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn only_a_human_reviewer_deletes_a_contradiction(pool: PgPool) {
    let (state, company_id, headers) = company(&pool, "contradiction-delete").await;
    let older = memory(&pool, company_id, "Alice owns billing", "finance-agent").await;
    let newer = memory(&pool, company_id, "Bob owns billing", "sales-agent").await;
    contradiction(&pool, company_id, newer, older).await;
    let edge_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM memory_edges WHERE company_id=$1 AND relation_type='contradicts'",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let (status, payload) = call(
        state.clone(),
        "DELETE",
        format!("/api/company/companies/{company_id}/memory-edges/{edge_id}"),
        headers.clone(),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{payload}");
    assert!(
        edge_exists(&pool, edge_id).await,
        "an agent cannot settle a contradiction by deleting it"
    );
    assert!(
        governance_event(&pool, company_id, "memory_edge_delete_refused").await,
        "the refused delete leaves a receipt"
    );

    super::super::memory_review::tests::attest_human(&pool, company_id).await;
    let (status, payload) = call(
        state,
        "DELETE",
        format!("/api/company/companies/{company_id}/memory-edges/{edge_id}"),
        headers,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{payload}");
    assert!(
        !edge_exists(&pool, edge_id).await,
        "a human reviewer may delete it"
    );
    assert!(governance_event(&pool, company_id, "memory_edge_deleted").await);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn edge_api_cannot_retire_one_side_of_a_contested_pair(pool: PgPool) {
    let (state, company_id, headers) = company(&pool, "contradiction-edge-supersede").await;
    let older = memory(&pool, company_id, "Alice owns billing", "finance-agent").await;
    let newer = memory(&pool, company_id, "Bob owns billing", "sales-agent").await;
    contradiction(&pool, company_id, newer, older).await;

    let (status, payload) = call(
        state,
        "POST",
        format!("/api/company/companies/{company_id}/memory/{newer}/edges"),
        headers,
        Some(json!({"to_memory_id": older, "relation_type": "supersedes"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{payload}");
    let older_current: bool = sqlx::query_scalar(
        "SELECT is_latest FROM company_memory_entries WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(older)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(
        older_current,
        "the contested claim stays current until a human decides"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn human_delete_of_a_contested_memory_waits_for_resolution(pool: PgPool) {
    let (state, company_id, headers) = company(&pool, "contradiction-entry-delete").await;
    super::super::memory_review::tests::attest_human(&pool, company_id).await;
    let older = memory(&pool, company_id, "Alice owns billing", "finance-agent").await;
    let newer = memory(&pool, company_id, "Bob owns billing", "sales-agent").await;
    contradiction(&pool, company_id, newer, older).await;
    let exists = |id: Uuid| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM company_memory_entries WHERE id=$1)",
            )
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };

    let (status, payload) = call(
        state.clone(),
        "DELETE",
        format!("/api/company/companies/{company_id}/memory/{older}"),
        headers.clone(),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{payload}");
    assert_eq!(payload["contested_with"], json!([newer.to_string()]));
    assert!(exists(older).await, "the contested memory is kept");
    assert!(governance_event(&pool, company_id, "memory_delete_refused").await);

    let (status, payload) = call(
        state.clone(),
        "POST",
        format!("/api/company/companies/{company_id}/memory-contradictions/resolve"),
        headers.clone(),
        Some(json!({"memory_ids": [older, newer], "resolution": "compatible"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{payload}");
    let (status, payload) = call(
        state,
        "DELETE",
        format!("/api/company/companies/{company_id}/memory/{older}"),
        headers,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "after resolution the delete proceeds: {payload}"
    );
    assert!(!exists(older).await);
}
