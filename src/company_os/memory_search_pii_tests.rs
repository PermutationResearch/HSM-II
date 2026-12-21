//! Public HTTP regression coverage: memory search never serves a PII body raw.
//!
//! Ingestion keeps the original text in `body` and the masked text in
//! `redacted_body`, and sets `contains_pii` (migration 20260411100000). Every
//! search-result path must hand back the masked text for such rows: unified
//! company search, the memory route's hybrid hits, and its FTS/list fallback on
//! both retrieval surfaces.
use super::delegation_posture_tests::delegated_headers;
use super::*;
use axum::http::Request;
use tower::ServiceExt;

const RAW_EMAIL: &str = "dana.leak@example.com";
const RAW_PHONE: &str = "+1 514 555 0199";
const REDACTED: &str = "Call Dana at [redacted] or [redacted] about the zephyrine invoice";

struct Fixture {
    state: ConsoleState,
    company_id: Uuid,
    pii_memory: Uuid,
    headers: HeaderMap,
}

async fn fixture(pool: &PgPool, slug: &str) -> Fixture {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .unwrap();
    let pii_memory: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_memory_entries
               (company_id, scope, title, body, contains_pii, redacted_body)
           VALUES ($1, 'shared', 'Zephyrine vendor contact', $2, true, $3)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(format!(
        "Call Dana at {RAW_EMAIL} or {RAW_PHONE} about the zephyrine invoice"
    ))
    .bind(REDACTED)
    .fetch_one(pool)
    .await
    .unwrap();
    let headers = delegated_headers(pool, company_id, slug).await;
    memory_review::tests::attest_human(pool, company_id).await;
    Fixture {
        state: ConsoleState::new(
            std::path::PathBuf::from("/tmp/memory-search-pii"),
            Some(pool.clone()),
        ),
        company_id,
        pii_memory,
        headers,
    }
}

async fn get_json(fixture: &Fixture, uri: String) -> Value {
    let mut request = Request::builder()
        .method("GET")
        .uri(uri)
        .body(Body::empty())
        .unwrap();
    *request.headers_mut() = fixture.headers.clone();
    let response = router()
        .merge(super::super::company_search::router())
        .with_state(fixture.state.clone())
        .oneshot(request)
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1_000_000)
        .await
        .unwrap();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(status, StatusCode::OK, "unexpected response: {body}");
    body
}

fn assert_no_raw_pii(path: &str, response: &Value) {
    let text = response.to_string();
    assert!(
        !text.contains(RAW_EMAIL) && !text.contains(RAW_PHONE),
        "{path} served the raw PII body: {text}"
    );
}

fn memory_entry<'a>(response: &'a Value, id: Uuid) -> &'a Value {
    response["entries"]
        .as_array()
        .and_then(|entries| {
            entries
                .iter()
                .find(|entry| entry["id"] == json!(id.to_string()))
        })
        .unwrap_or_else(|| panic!("memory {id} missing from {response}"))
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn unified_search_serves_the_redacted_body_for_a_pii_memory(pool: PgPool) {
    let fixture = fixture(&pool, "pii-unified-search").await;
    let response = get_json(
        &fixture,
        format!(
            "/api/company/companies/{}/search?q=zephyrine&kinds=memory",
            fixture.company_id
        ),
    )
    .await;
    let hit = response["results"]
        .as_array()
        .and_then(|hits| {
            hits.iter()
                .find(|hit| hit["id"] == json!(fixture.pii_memory.to_string()))
        })
        .unwrap_or_else(|| panic!("PII memory missing from unified search: {response}"));
    assert_eq!(hit["snippet"], json!(REDACTED));
    assert_no_raw_pii("unified search", &response);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn memory_search_hybrid_hits_serve_the_redacted_body(pool: PgPool) {
    let fixture = fixture(&pool, "pii-hybrid-search").await;
    let response = get_json(
        &fixture,
        format!(
            // The fixture inserts an entry directly, without summary chunks.
            "/api/company/companies/{}/memory?q=zephyrine&surface=full",
            fixture.company_id
        ),
    )
    .await;
    assert!(
        response["search"].is_object(),
        "the hybrid path must answer this query, not the fallback: {response}"
    );
    assert_eq!(
        memory_entry(&response, fixture.pii_memory)["body"],
        json!(REDACTED)
    );
    assert_no_raw_pii("hybrid memory search", &response);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn memory_list_fallback_serves_the_redacted_body_on_both_surfaces(pool: PgPool) {
    let fixture = fixture(&pool, "pii-list-fallback").await;
    let clean_memory: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_memory_entries (company_id, scope, title, body)
           VALUES ($1, 'shared', 'Clean note', 'nothing sensitive here')
           RETURNING id"#,
    )
    .bind(fixture.company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    for surface in ["l0_l1", "full"] {
        let response = get_json(
            &fixture,
            format!(
                "/api/company/companies/{}/memory?surface={surface}",
                fixture.company_id
            ),
        )
        .await;
        assert!(
            response.get("search").is_none(),
            "an empty query must take the fallback list: {response}"
        );
        assert_eq!(
            memory_entry(&response, fixture.pii_memory)["body"],
            json!(REDACTED),
            "surface {surface}"
        );
        assert_eq!(
            memory_entry(&response, clean_memory)["body"],
            json!("nothing sensitive here"),
            "surface {surface}: a row without PII keeps its body"
        );
        assert_no_raw_pii(&format!("memory list ({surface})"), &response);
    }
}
