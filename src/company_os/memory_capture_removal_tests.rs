//! Public HTTP regression coverage for capture deletion and tenant opacity.
use super::*;
use axum::http::Request;
use tower::ServiceExt;

async fn fixture(pool: &PgPool, slug: &str) -> (ConsoleState, Uuid, Uuid, HeaderMap) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .unwrap();
    let memory_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_memory_entries(company_id,scope,title,body) VALUES($1,'shared','capture','private capture') RETURNING id",
    ).bind(company_id).fetch_one(pool).await.unwrap();
    let headers = delegation_posture_tests::delegated_headers(pool, company_id, slug).await;
    memory_review::tests::attest_human(pool, company_id).await;
    (
        ConsoleState::new(
            std::path::PathBuf::from("/tmp/memory-capture-removal"),
            Some(pool.clone()),
        ),
        company_id,
        memory_id,
        headers,
    )
}

async fn capture(pool: &PgPool, company: Uuid, memory: Option<Uuid>, parent: Option<Uuid>) -> Uuid {
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO memory_artifacts(company_id,memory_id,parent_artifact_id,media_type,source_type,source_uri,extracted_text,redacted_text,metadata) VALUES($1,$2,$3,'text','text',$4,'private capture','private redaction',jsonb_build_object('job_payload','private source')) RETURNING id",
    ).bind(company).bind(memory).bind(parent).bind(format!("https://capture.invalid/{}", Uuid::new_v4()))
        .fetch_one(pool).await.unwrap();
    sqlx::query("INSERT INTO memory_chunks(company_id,artifact_id,memory_id,chunk_index,text) VALUES($1,$2,$3,0,'private chunk')")
        .bind(company).bind(id).bind(memory).execute(pool).await.unwrap();
    id
}

async fn response(
    state: ConsoleState,
    method: &str,
    uri: String,
    headers: HeaderMap,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .body(Body::empty())
        .unwrap();
    *request.headers_mut() = headers;
    let result = router()
        .merge(super::super::memory_engine::router())
        .with_state(state)
        .oneshot(request)
        .await
        .unwrap();
    let status = result.status();
    let body = axum::body::to_bytes(result.into_body(), 1_000_000)
        .await
        .unwrap();
    (status, serde_json::from_slice(&body).unwrap())
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn permitted_memory_delete_removes_capture_descendants_and_refresh_sources(pool: PgPool) {
    let (state, company, memory, headers) = fixture(&pool, "capture-delete").await;
    let root = capture(&pool, company, Some(memory), None).await;
    let child = capture(&pool, company, None, Some(root)).await;
    let grandchild = capture(&pool, company, None, Some(child)).await;
    let (_, foreign_company, foreign_memory, _) = fixture(&pool, "capture-foreign").await;
    let foreign = capture(&pool, foreign_company, Some(foreign_memory), None).await;
    sqlx::query("INSERT INTO company_memory_source_watches(company_id,source_uri,created_by,latest_artifact_id) VALUES($1,'https://capture.invalid/watch','operator',$2)")
        .bind(company).bind(grandchild).execute(&pool).await.unwrap();
    let result = response(
        state.clone(),
        "DELETE",
        format!("/api/company/companies/{company}/memory/{memory}"),
        headers.clone(),
    )
    .await;
    assert_eq!(
        result.0,
        StatusCode::OK,
        "permitted removal: {:?}",
        result.1
    );
    for id in [root, child, grandchild] {
        let result = response(
            state.clone(),
            "GET",
            format!("/api/company/companies/{company}/memory/artifacts/{id}"),
            headers.clone(),
        )
        .await;
        assert_eq!(
            result,
            (StatusCode::NOT_FOUND, json!({"error":"artifact not found"})),
            "withdrawn capture remains retrievable"
        );
    }
    let chunks: i64 = sqlx::query_scalar("SELECT count(*) FROM memory_chunks WHERE company_id=$1")
        .bind(company)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        chunks, 0,
        "descendant source chunks must not survive removal"
    );
    let watches: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_memory_source_watches WHERE company_id=$1",
    )
    .bind(company)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(watches, 0, "removed source must not automatically refresh");
    let foreign_present: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM memory_artifacts WHERE id=$1)")
            .bind(foreign)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        foreign_present,
        "another tenant's capture must remain untouched"
    );
    let receipt: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM governance_events WHERE company_id=$1 AND action='memory_deleted' AND subject_id=$2)")
        .bind(company).bind(memory.to_string()).fetch_one(&pool).await.unwrap();
    assert!(
        receipt,
        "permitted deletion must retain its governance receipt"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn explicit_memory_withdrawal_removes_capture_but_retains_claim(pool: PgPool) {
    let (state, company, memory, headers) = fixture(&pool, "capture-withdraw").await;
    let artifact = capture(&pool, company, Some(memory), None).await;
    sqlx::query("UPDATE company_memory_entries SET valid_to=now()-interval '1 second',is_latest=false WHERE company_id=$1 AND id=$2")
        .bind(company).bind(memory).execute(&pool).await.unwrap();
    let result = response(
        state,
        "GET",
        format!("/api/company/companies/{company}/memory/artifacts/{artifact}"),
        headers,
    )
    .await;
    assert_eq!(
        result.0,
        StatusCode::NOT_FOUND,
        "withdrawn source remains exposed"
    );
    let retained: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_memory_entries_stored WHERE id=$1)",
    )
    .bind(memory)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(retained, "withdrawal preserves historical claim");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn memory_and_capture_reads_hide_foreign_resource_existence(pool: PgPool) {
    let (state, company, _, headers) = fixture(&pool, "capture-read-parity").await;
    let (_, foreign_company, foreign_memory, _) = fixture(&pool, "capture-read-foreign").await;
    let foreign_artifact = capture(&pool, foreign_company, Some(foreign_memory), None).await;
    for (suffix, foreign) in [
        ("memory", foreign_memory),
        ("memory/artifacts", foreign_artifact),
    ] {
        let absent = response(
            state.clone(),
            "GET",
            format!(
                "/api/company/companies/{company}/{suffix}/{}",
                Uuid::new_v4()
            ),
            headers.clone(),
        )
        .await;
        let foreign = response(
            state.clone(),
            "GET",
            format!("/api/company/companies/{company}/{suffix}/{foreign}"),
            headers.clone(),
        )
        .await;
        assert_eq!(absent.0, StatusCode::NOT_FOUND);
        assert_eq!(
            absent, foreign,
            "absent and foreign {suffix} must have identical HTTP responses"
        );
    }
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn memory_delete_refuses_to_erase_a_shared_capture_and_records_receipt(pool: PgPool) {
    let (state, company, memory, headers) = fixture(&pool, "capture-shared-delete").await;
    let root = capture(&pool, company, Some(memory), None).await;
    let other: Uuid = sqlx::query_scalar("INSERT INTO company_memory_entries(company_id,scope,title,body) VALUES($1,'shared','other','other claim') RETURNING id")
        .bind(company).fetch_one(&pool).await.unwrap();
    let shared = capture(&pool, company, Some(other), Some(root)).await;
    let result = response(
        state,
        "DELETE",
        format!("/api/company/companies/{company}/memory/{memory}"),
        headers,
    )
    .await;
    assert_eq!(
        result.0,
        StatusCode::CONFLICT,
        "shared source removal must refuse: {:?}",
        result.1
    );
    let remaining: i64 =
        sqlx::query_scalar("SELECT count(*) FROM memory_artifacts WHERE id=ANY($1)")
            .bind(vec![root, shared])
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(remaining, 2, "refused deletion is atomic");
    let receipt: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM governance_events WHERE company_id=$1 AND action='memory_delete_refused' AND subject_id=$2 AND payload->>'reason_code'='memory_capture_still_shared')")
        .bind(company).bind(memory.to_string()).fetch_one(&pool).await.unwrap();
    assert!(
        receipt,
        "shared source refusal retains a reason-coded receipt"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn public_retrieval_defaults_to_current_claims_and_preserves_explicit_history(pool: PgPool) {
    let (_, company, memory, _) = fixture(&pool, "capture-current-retrieval").await;
    sqlx::query("UPDATE company_memory_entries SET title='synthetic nebula code',body='synthetic nebula code',summary_l0='synthetic nebula code' WHERE id=$1")
        .bind(memory).execute(&pool).await.unwrap();
    let expired: Uuid = sqlx::query_scalar("INSERT INTO company_memory_entries(company_id,scope,title,body,summary_l0,valid_to) VALUES($1,'shared','synthetic nebula code','expired nebula code','synthetic nebula code',now()-interval '1 hour') RETURNING id")
        .bind(company).fetch_one(&pool).await.unwrap();
    let superseded: Uuid = sqlx::query_scalar("INSERT INTO company_memory_entries(company_id,scope,title,body,summary_l0,is_latest) VALUES($1,'shared','synthetic nebula code','superseded nebula code','synthetic nebula code',false) RETURNING id")
        .bind(company).fetch_one(&pool).await.unwrap();
    let future: Uuid = sqlx::query_scalar("INSERT INTO company_memory_entries(company_id,scope,title,body,summary_l0,valid_from) VALUES($1,'shared','synthetic nebula code','future nebula code','synthetic nebula code',now()+interval '1 day') RETURNING id")
        .bind(company).fetch_one(&pool).await.unwrap();
    // The canonical L0/L1 search ranks captured chunks, not bare stored entries.
    // Give every temporal state the same observable capture surface.
    for id in [memory, expired, superseded, future] {
        capture(&pool, company, Some(id), None).await;
    }
    let mut options = hybrid::HybridSearchOptions::for_scope("shared", Uuid::nil());
    options.path = RetrievalPath::Fast;
    options.surface = RetrievalSurface::L0L1;
    let (current, _) = hybrid::hybrid_search_memory_debug(&pool, company, "nebula", &options)
        .await
        .unwrap();
    assert_eq!(
        current.iter().map(|row| row.id).collect::<Vec<_>>(),
        vec![memory],
        "default recall must exclude expired, future and superseded claims"
    );
    options.latest_only = false;
    options.valid_at = Some(Utc::now() - chrono::Duration::hours(2));
    let (historic, _) = hybrid::hybrid_search_memory_debug(&pool, company, "nebula", &options)
        .await
        .unwrap();
    assert!(
        historic.iter().any(|row| row.id == expired),
        "explicit historical query retains the former claim"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn as_of_retrieval_returns_the_version_that_held_then(pool: PgPool) {
    let (_, company, _, _) = fixture(&pool, "capture-as-of-supersession").await;
    let changed_at = Utc::now() - chrono::Duration::hours(1);
    let former: Uuid = sqlx::query_scalar("INSERT INTO company_memory_entries(company_id,scope,title,body,summary_l0,is_latest,valid_to) VALUES($1,'shared','synthetic quasar owner','former quasar owner','synthetic quasar owner',false,$2) RETURNING id")
        .bind(company).bind(changed_at).fetch_one(&pool).await.unwrap();
    let current: Uuid = sqlx::query_scalar("INSERT INTO company_memory_entries(company_id,scope,title,body,summary_l0,valid_from) VALUES($1,'shared','synthetic quasar owner','current quasar owner','synthetic quasar owner',$2) RETURNING id")
        .bind(company).bind(changed_at).fetch_one(&pool).await.unwrap();
    sqlx::query("INSERT INTO memory_edges(company_id,from_memory_id,to_memory_id,relation_type,metadata) VALUES($1,$2,$3,'supersedes',jsonb_build_object('supersession','change','effective_at',$4::text))")
        .bind(company).bind(current).bind(former).bind(changed_at.to_rfc3339())
        .execute(&pool).await.unwrap();
    for id in [former, current] {
        capture(&pool, company, Some(id), None).await;
    }
    let mut options = hybrid::HybridSearchOptions::for_scope("shared", Uuid::nil());
    options.path = RetrievalPath::Fast;
    options.surface = RetrievalSurface::L0L1;
    options.valid_at = Some(changed_at - chrono::Duration::hours(1));
    let (then, _) = hybrid::hybrid_search_memory_debug(&pool, company, "quasar", &options)
        .await
        .unwrap();
    assert_eq!(
        then.iter().map(|row| row.id).collect::<Vec<_>>(),
        vec![former],
        "with supersession resolved, an earlier instant returns the version that held then"
    );
    options.valid_at = Some(Utc::now());
    let (now, _) = hybrid::hybrid_search_memory_debug(&pool, company, "quasar", &options)
        .await
        .unwrap();
    assert_eq!(
        now.iter().map(|row| row.id).collect::<Vec<_>>(),
        vec![current],
        "the present instant returns only the successor"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn runtime_role_human_delete_succeeds_without_token_table_access(pool: PgPool) {
    let (_, company, memory, headers) = fixture(&pool, "runtime-role-memory-delete").await;
    let (_, foreign, foreign_memory, _) = fixture(&pool, "runtime-role-memory-foreign").await;
    let runtime = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .after_connect(|connection, _| {
            Box::pin(async move {
                sqlx::query("SET ROLE hsm_company_runtime")
                    .execute(connection)
                    .await?;
                Ok(())
            })
        })
        .connect_with((*pool.connect_options()).clone())
        .await
        .unwrap();
    let token_access = sqlx::query("SELECT token_hash FROM company_principal_tokens LIMIT 1")
        .fetch_optional(&runtime)
        .await;
    assert!(
        token_access.is_err(),
        "runtime must not receive principal-token secret hash SELECT"
    );
    assert_eq!(
        token_access
            .unwrap_err()
            .as_database_error()
            .and_then(|e| e.code())
            .as_deref(),
        Some("42501")
    );
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/runtime-role-memory-delete"),
        Some(runtime.clone()),
    );
    let (status, body) = response(
        state.clone(),
        "DELETE",
        format!("/api/company/companies/{foreign}/memory/{foreign_memory}"),
        headers.clone(),
    )
    .await;
    assert!(
        status.is_client_error(),
        "foreign token must fail without a server error: {status} {body}"
    );
    let mut wrong = headers.clone();
    wrong.insert(
        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
        "wrong-secret-token".parse().unwrap(),
    );
    let (status, body) = response(
        state.clone(),
        "DELETE",
        format!("/api/company/companies/{company}/memory/{memory}"),
        wrong,
    )
    .await;
    assert!(
        status.is_client_error(),
        "wrong token must fail without a server error: {status} {body}"
    );
    let (status, body) = response(
        state.clone(),
        "DELETE",
        format!("/api/company/companies/{company}/memory/{memory}"),
        headers.clone(),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "attested human can delete through the public runtime-role route: {body}"
    );
    let remaining: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_memory_entries WHERE company_id=$1 AND id=$2",
    )
    .bind(company)
    .bind(memory)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(remaining, 0);
    let model_memory: Uuid = sqlx::query_scalar("INSERT INTO company_memory_entries(company_id,scope,title,body) VALUES($1,'shared','model refusal','retain') RETURNING id").bind(company).fetch_one(&pool).await.unwrap();
    sqlx::query("UPDATE company_agents SET adapter_type='codex' WHERE company_id=$1 AND name='memory-worker'").bind(company).execute(&pool).await.unwrap();
    let (status, body) = response(
        state,
        "DELETE",
        format!("/api/company/companies/{company}/memory/{model_memory}"),
        headers,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "model-backed owner must not inherit human authority: {body}"
    );
    let receipts:i64=sqlx::query_scalar("SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='memory_delete_refused' AND subject_id=$2").bind(company).bind(model_memory.to_string()).fetch_one(&pool).await.unwrap();
    assert_eq!(
        receipts, 1,
        "model refusal must retain its governed receipt"
    );
    runtime.close().await;
}
