use super::property_fixture::*;
use super::retained_fixture::*;
use super::*;
use base64::Engine as _;

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn retained_bytes_support_bound_json_graphql_and_all_documentary_answers() {
    let r = RetainedFixture::new(Duration::zero()).await;
    let documents = r.upload["retained_document_bindings"]["documents"]
        .as_array()
        .unwrap();
    assert_eq!(documents.len(), 8);
    let mut prior = "";
    for binding in documents {
        let id = binding["document_id"].as_str().unwrap();
        assert!(id > prior, "bindings must have stable document ordering");
        prior = id;
        Uuid::parse_str(binding["retained_document_id"].as_str().unwrap()).unwrap();
        let input = r.request["retained_documents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["document_id"] == id)
            .unwrap();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(input["content_base64"].as_str().unwrap())
            .unwrap();
        assert_eq!(binding["byte_length"], bytes.len());
        let declared = r.property.evidence["documents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["document_id"] == id)
            .unwrap();
        assert_eq!(
            binding["digest"], declared["digest"],
            "server binding must identify the exact known source bytes"
        );
        assert!(binding.get("content").is_none() && binding.get("content_base64").is_none());
    }
    for (question, hand_gold) in [
        (selected_question(), selected_gold()),
        (paid_question(), paid_gold()),
        (intercom_question("2026-05-31"), intercom_gold(true)),
        (incidents_question(), incidents_gold()),
    ] {
        let query = r.query(question, historical());
        let typed = r.property.compile(query.clone()).await;
        let graphql = r.property.compile(bound_graphql(query)).await;
        for field in ["definition_id", "version_id", "candidate"] {
            assert_eq!(
                typed[field], graphql[field],
                "bound frontend identity differs at {field}"
            );
        }
        let gold = r.gold(hand_gold);
        let certificate = r.property.certify(&typed, gold.clone()).await;
        let (status, answer) = r.property.assert_answer(&typed, certificate, &gold).await;
        RetainedFixture::assert_integrity(&answer, 8);
        assert_eq!(
            answer["validation"]["query_instance_certification"]["source_evidence_state"],
            "asserted"
        );
        println!(
            "\nHSM_RETAINED_HTTP_CASE {}",
            json!({"fixture_kind":"synthetic_retained_documents",
            "authority":"owned_synthetic_fixture","question_kind":answer["rows"][0]["answer"]["kind"],
            "status":status.as_u16(),"body":answer,"certificate_id":certificate,
            "receipt_id":answer["execution_receipt_id"],
            "source_integrity":answer["validation"]["query_instance_certification"]["source_integrity"]})
        );
    }
    r.property
        .refuse_compile(
            r.query(missing_annex_question(), historical()),
            StatusCode::BAD_REQUEST,
            "heating_annex_evidence_missing",
        )
        .await;
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn retained_intake_rejects_bad_or_incomplete_bytes_without_partial_snapshots() {
    let r = RetainedFixture::new(Duration::zero()).await;
    for (case, code, status) in [
        (
            "hash",
            "retained_document_digest_mismatch",
            StatusCode::BAD_REQUEST,
        ),
        (
            "duplicate",
            "retained_document_duplicate",
            StatusCode::BAD_REQUEST,
        ),
        (
            "missing",
            "retained_document_missing",
            StatusCode::BAD_REQUEST,
        ),
        (
            "extra",
            "retained_document_unknown",
            StatusCode::BAD_REQUEST,
        ),
        (
            "base64",
            "retained_document_base64_invalid",
            StatusCode::BAD_REQUEST,
        ),
        (
            "empty_bytes",
            "retained_document_empty",
            StatusCode::BAD_REQUEST,
        ),
        (
            "empty_documents",
            "retained_document_count_invalid",
            StatusCode::BAD_REQUEST,
        ),
        (
            "unknown_child",
            "invalid_snapshot_request",
            StatusCode::BAD_REQUEST,
        ),
        (
            "future_capture",
            "source_snapshot_future",
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
    ] {
        let mut request = r.fresh_request();
        match case {
            "hash" => {
                request["retained_documents"][0]["content_base64"] =
                    json!(base64::engine::general_purpose::STANDARD
                        .encode(b"different synthetic source bytes"))
            }
            "duplicate" => {
                let first = request["retained_documents"][0].clone();
                request["retained_documents"]
                    .as_array_mut()
                    .unwrap()
                    .push(first);
            }
            "missing" => {
                request["retained_documents"].as_array_mut().unwrap().pop();
            }
            "extra" => request["retained_documents"].as_array_mut().unwrap().push(
                json!({"document_id":"undeclared-synthetic-document","content_base64":"eA=="}),
            ),
            "base64" => request["retained_documents"][0]["content_base64"] = json!("not%base64"),
            "empty_bytes" => request["retained_documents"][0]["content_base64"] = json!(""),
            "empty_documents" => request["retained_documents"] = json!([]),
            "unknown_child" => {
                request["retained_documents"][0]["url"] = json!("https://invalid.example/source")
            }
            "future_capture" => {
                request["captured_at"] = json!((Utc::now() + Duration::hours(1)).to_rfc3339())
            }
            _ => unreachable!(),
        }
        r.refuse_upload(request, status, code).await;
    }
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_business_retained_documents WHERE company_id=$1",
    )
    .bind(r.property.authority.company)
    .fetch_one(&r.property.authority.admin)
    .await
    .unwrap();
    assert_eq!(count, 8, "failed requests must retain no extra byte rows");
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn retained_intake_enforces_size_and_authenticated_tenant_source_scope() {
    let r = RetainedFixture::new(Duration::zero()).await;
    let mut oversized = r.fresh_request();
    r.replace_bytes(&mut oversized, 0, &vec![b'x'; 2 * 1024 * 1024 + 1])
        .await;
    r.refuse_upload(
        oversized,
        StatusCode::PAYLOAD_TOO_LARGE,
        "retained_document_too_large",
    )
    .await;
    let mut combined = r.fresh_request();
    for index in 0..4 {
        r.replace_bytes(&mut combined, index, &vec![b'x'; 2 * 1024 * 1024])
            .await;
    }
    r.replace_bytes(&mut combined, 4, b"x").await;
    r.refuse_upload(
        combined,
        StatusCode::PAYLOAD_TOO_LARGE,
        "retained_document_too_large",
    )
    .await;
    let f = &r.property.authority;
    let before = f.refusals().await;
    let (status, body) = f.request(&snapshot_path(f), None, r.fresh_request()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    f.assert_refusal_receipt_for(before, None, "retained intake missing principal (HTTP 401)")
        .await;
    let mut foreign_source = r.fresh_request();
    foreign_source["source_id"] = json!(f.foreign_source);
    let before = f.refusals().await;
    let (status, body) = f
        .request(&snapshot_path(f), Some(&f.reviewer), foreign_source)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    f.assert_refusal_receipt_for(before, None, "retained intake foreign source (HTTP 404)")
        .await;
    let foreign = RetainedFixture::new(Duration::zero()).await;
    let mut query = r.query(selected_question(), historical());
    query["snapshot_id"] = json!(foreign.property.snapshot);
    r.property
        .refuse_compile(query, StatusCode::CONFLICT, "source_snapshot_mismatch")
        .await;
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn bound_queries_require_database_proof_and_ignore_forged_verification_labels() {
    let r = RetainedFixture::new(Duration::zero()).await;
    let f = &r.property.authority;
    let mut request = r.fresh_request();
    request
        .as_object_mut()
        .unwrap()
        .remove("retained_documents");
    request["evidence_state"] = json!("verified");
    request["retained_document_bindings"] = r.upload["retained_document_bindings"].clone();
    request["manifest"]["retained_document_bindings"] =
        r.upload["retained_document_bindings"].clone();
    let (status, body) = f
        .request(&snapshot_path(f), Some(&f.reviewer), request)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["snapshot"]["evidence_state"], "asserted");
    assert!(body.get("retained_document_bindings").is_none());
    assert!(body.get("document_byte_integrity").is_none());
    let snapshot = Uuid::parse_str(body["snapshot"]["id"].as_str().unwrap()).unwrap();
    let mut query = r.query(selected_question(), historical());
    query["snapshot_id"] = json!(snapshot);
    r.property
        .refuse_compile(
            query,
            StatusCode::BAD_REQUEST,
            "retained_document_binding_missing",
        )
        .await;
    let mut caller_proof = r.query(selected_question(), historical());
    caller_proof["retained_document_bindings"] = r.upload["retained_document_bindings"].clone();
    r.property
        .refuse_compile(
            caller_proof,
            StatusCode::BAD_REQUEST,
            "invalid_compile_request",
        )
        .await;
    let invalid_key = seed_bound_artifact_without_contract(f).await;
    let before = f.refusals().await;
    let (status, body) = f
        .request(
            &f.path("query"),
            Some(&f.worker),
            json!({"query_key":invalid_key,"query_version":1,"parameters":{}}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body["code"], "compiled_contract_invalid",
        "missing bound compiler contract must be the first defect: HTTP {status}: {body}"
    );
    f.assert_refusal_receipt(before, Some("compiled_contract_invalid"))
        .await;
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn retained_bytes_are_immutable_and_readonly_reads_only_tenant_metadata() {
    let r = RetainedFixture::new(Duration::zero()).await;
    let other = RetainedFixture::new(Duration::zero()).await;
    let f = &r.property.authority;
    for sql in ["UPDATE company_business_retained_documents SET content='changed'::bytea WHERE company_id=$1",
        "DELETE FROM company_business_retained_documents WHERE company_id=$1"] {
        let error=sqlx::query(sql).bind(f.company).execute(&f.admin).await.expect_err("retained records must remain immutable even under fixture administration");
        assert_eq!(error.as_database_error().and_then(|e|e.code()).as_deref(),Some("55000"));
    }
    let mut tx = f.read_only.begin().await.unwrap();
    sqlx::query("SET TRANSACTION READ ONLY")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(f.company)
        .execute(&mut *tx)
        .await
        .unwrap();
    let count: i64 = sqlx::query_scalar(
        "SELECT count(id) FROM company_business_retained_documents WHERE company_id=$1",
    )
    .bind(f.company)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(count, 8);
    let foreign: i64 = sqlx::query_scalar(
        "SELECT count(id) FROM company_business_retained_documents WHERE company_id=$1",
    )
    .bind(other.property.authority.company)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(foreign, 0, "signed tenant scope must hide other companies");
    let error = sqlx::query_scalar::<_, Vec<u8>>(
        "SELECT content FROM company_business_retained_documents LIMIT 1",
    )
    .fetch_one(&mut *tx)
    .await
    .expect_err("readonly analytics must not read retained source bytes");
    assert_eq!(
        error.as_database_error().and_then(|e| e.code()).as_deref(),
        Some("42501")
    );
    tx.rollback().await.unwrap();
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn retained_historical_snapshot_is_supported_while_recent_stale_intake_refuses() {
    let r = RetainedFixture::new(Duration::days(8)).await;
    let compiled = r
        .property
        .compile(r.query(selected_question(), historical()))
        .await;
    let gold = r.gold(selected_gold());
    let certificate = r.property.certify(&compiled, gold.clone()).await;
    let (_, answer) = r
        .property
        .assert_answer(&compiled, certificate, &gold)
        .await;
    RetainedFixture::assert_integrity(&answer, 8);
    r.property
        .refuse_compile(
            r.query(selected_question(), recent(604800)),
            StatusCode::UNPROCESSABLE_ENTITY,
            "source_snapshot_stale",
        )
        .await;
    for age in [0, 604801] {
        r.property
            .refuse_compile(
                r.query(selected_question(), recent(age)),
                StatusCode::BAD_REQUEST,
                "invalid_snapshot_freshness",
            )
            .await;
    }
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn retained_recent_expiry_blocks_new_certification_and_existing_certificate_execution() {
    let r = RetainedFixture::new(Duration::zero()).await;
    let compiled = r
        .property
        .compile(r.query(selected_question(), recent(30)))
        .await;
    let gold = r.gold(selected_gold());
    let certificate = r.property.certify(&compiled, gold.clone()).await;
    let (_, answer) = r
        .property
        .assert_answer(&compiled, certificate, &gold)
        .await;
    RetainedFixture::assert_integrity(&answer, 8);
    let f = &r.property.authority;
    tokio::time::timeout(std::time::Duration::from_secs(35), async {
        loop {
            let expired: bool = sqlx::query_scalar(
                "SELECT clock_timestamp()>$1::timestamptz+interval '30 seconds'",
            )
            .bind(&r.captured_at)
            .fetch_one(&f.admin)
            .await
            .unwrap();
            if expired {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("real source-intake deadline must pass within its bounded clock wait");
    let evidence = r
        .property
        .reconciliation(&compiled, gold.clone(), gold, r.property.snapshot)
        .await;
    let before = f.refusals().await;
    let (status, body) = f
        .request(
            &f.path("certifications"),
            Some(&f.reviewer),
            Fixture::certification_body(&compiled, &evidence),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "source_snapshot_stale");
    f.assert_refusal_receipt(before, Some("source_snapshot_stale"))
        .await;
    let before = f.refusals().await;
    let (status, body) = r.property.execute(&compiled, Some(certificate)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "source_snapshot_stale");
    f.assert_refusal_receipt(before, Some("source_snapshot_stale"))
        .await;
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn retained_proof_is_revalidated_after_explicit_owned_fixture_corruption() {
    let r = RetainedFixture::new(Duration::zero()).await;
    let other = RetainedFixture::new(Duration::zero()).await;
    let compiled = r
        .property
        .compile(r.query(selected_question(), historical()))
        .await;
    let certificate = r.property.certify(&compiled, r.gold(selected_gold())).await;
    let f = &r.property.authority;
    // Intentional corruption of this process-owned test fixture only. The
    // trigger is restored in the same transaction, before any public request.
    let mut corruption = f.admin.begin().await.unwrap();
    sqlx::query("ALTER TABLE company_business_retained_documents DISABLE TRIGGER company_business_retained_documents_append_only")
        .execute(&mut *corruption).await.unwrap();
    let deleted=sqlx::query("DELETE FROM company_business_retained_documents WHERE company_id=$1 AND snapshot_id=$2 AND document_id='face-a'")
        .bind(f.company).bind(r.property.snapshot).execute(&mut *corruption).await.unwrap();
    assert_eq!(deleted.rows_affected(), 1);
    sqlx::query("ALTER TABLE company_business_retained_documents ENABLE TRIGGER company_business_retained_documents_append_only")
        .execute(&mut *corruption).await.unwrap();
    corruption.commit().await.unwrap();
    let before = f.refusals().await;
    let (status, body) = r.property.execute(&compiled, Some(certificate)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "retained_document_binding_missing");
    f.assert_refusal_receipt(before, Some("retained_document_binding_missing"))
        .await;
    let receipts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_analytics_query_execution_receipts WHERE company_id=$1",
    )
    .bind(f.company)
    .fetch_one(&f.admin)
    .await
    .unwrap();
    assert_eq!(
        receipts, 0,
        "missing retained proof must publish no canonical answer"
    );
    let other_rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_business_retained_documents WHERE company_id=$1",
    )
    .bind(other.property.authority.company)
    .fetch_one(&f.admin)
    .await
    .unwrap();
    assert_eq!(
        other_rows, 8,
        "owned corruption must not affect another fixture company"
    );
}
