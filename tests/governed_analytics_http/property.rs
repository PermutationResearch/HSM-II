use super::property_fixture::*;
use super::*;

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn property_selected_invoices_and_payment_review_match_independent_gold() {
    let p = PropertyFixture::new(synthetic_evidence()).await;
    for (question, gold) in [
        (selected_question(), selected_gold()),
        (paid_question(), paid_gold()),
    ] {
        let compiled = p.compile(p.query(question)).await;
        let certificate = p.certify(&compiled, gold.clone()).await;
        p.assert_answer(&compiled, certificate, &gold).await;
    }
    let mut payment = paid_question();
    payment["kind"] = json!("payment_action");
    p.refuse_compile(
        p.query(payment),
        StatusCode::BAD_REQUEST,
        "payment_action_forbidden",
    )
    .await;
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn property_missing_annex_refuses_with_evidence_receipt() {
    let p = PropertyFixture::new(synthetic_evidence()).await;
    p.refuse_compile(
        p.query(missing_annex_question()),
        StatusCode::BAD_REQUEST,
        "heating_annex_evidence_missing",
    )
    .await;
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn property_intercom_history_preserves_later_completion_and_refuses_current_count() {
    let p = PropertyFixture::new(synthetic_evidence()).await;
    for (date, later) in [("2026-05-04", false), ("2026-05-31", true)] {
        let compiled = p.compile(p.query(intercom_question(date))).await;
        let gold = intercom_gold(later);
        let certificate = p.certify(&compiled, gold.clone()).await;
        p.assert_answer(&compiled, certificate, &gold).await;
    }
    p.refuse_compile(
        p.query(json!({"kind":"current_pending_count"})),
        StatusCode::BAD_REQUEST,
        "current_pending_count_not_established",
    )
    .await;
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn property_incident_namespace_links_do_not_infer_current_claims() {
    let p = PropertyFixture::new(synthetic_evidence()).await;
    let compiled = p.compile(p.query(incidents_question())).await;
    let gold = incidents_gold();
    let certificate = p.certify(&compiled, gold.clone()).await;
    p.assert_answer(&compiled, certificate, &gold).await;
    p.refuse_compile(
        p.query(json!({"kind":"current_open_claim_count"})),
        StatusCode::BAD_REQUEST,
        "current_open_claim_count_not_established",
    )
    .await;
    let mut merged = incidents_question();
    merged["merge_broker_and_insurer_namespaces"] = json!(true);
    p.refuse_compile(
        p.query(merged),
        StatusCode::BAD_REQUEST,
        "invalid_compile_request",
    )
    .await;
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn property_scope_and_malformed_evidence_are_refused() {
    let p = PropertyFixture::new(synthetic_evidence()).await;
    let mut wrong_building = p.query(selected_question());
    wrong_building["building_key"] = json!("synthetic-other-building");
    p.refuse_compile(
        wrong_building,
        StatusCode::BAD_REQUEST,
        "building_not_established",
    )
    .await;
    let foreign = PropertyFixture::new(synthetic_evidence()).await;
    let mut wrong_tenant = p.query(selected_question());
    wrong_tenant["snapshot_id"] = json!(foreign.snapshot);
    p.refuse_compile(
        wrong_tenant,
        StatusCode::CONFLICT,
        "source_snapshot_mismatch",
    )
    .await;
    let other_source: Uuid = sqlx::query_scalar("INSERT INTO company_business_sources(company_id,source_kind,name,status) VALUES($1,'orders','synthetic property secondary source','healthy') RETURNING id")
        .bind(p.authority.company).fetch_one(&p.authority.admin).await.unwrap();
    let before = p.authority.refusals().await;
    let (status, body) = p
        .authority
        .request(
            &p.authority.path("compile"),
            Some(&p.authority.worker),
            json!({"source_id":other_source,"query":p.query(selected_question())}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "source_snapshot_mismatch");
    p.authority
        .assert_refusal_receipt(before, Some("source_snapshot_mismatch"))
        .await;
    p.authority
        .policy("invoice", "external_report", "deny")
        .await;
    p.refuse_compile(
        p.query(selected_question()),
        StatusCode::FORBIDDEN,
        "business_data_policy_denied",
    )
    .await;
    for case in [
        "missing_manifest",
        "missing_document",
        "malformed_decimal",
        "duplicate_invoice",
        "duplicate_link",
    ] {
        let mut evidence = synthetic_evidence();
        match case {
            "missing_manifest" => evidence = Value::Null,
            "missing_document" => {
                evidence["documents"].as_array_mut().unwrap().remove(0);
            }
            "malformed_decimal" => evidence["invoice_revisions"][0]["face_total"] = json!("10,10"),
            "duplicate_invoice" => {
                let mut duplicate = evidence["invoice_revisions"][0].clone();
                duplicate["observation_id"] = json!("duplicate-revision");
                evidence["invoice_revisions"]
                    .as_array_mut()
                    .unwrap()
                    .push(duplicate);
            }
            "duplicate_link" => {
                let mut duplicate = evidence["incident_associations"][0].clone();
                duplicate["observation_id"] = json!("duplicate-link");
                evidence["incident_associations"]
                    .as_array_mut()
                    .unwrap()
                    .push(duplicate);
            }
            _ => unreachable!(),
        }
        let invalid = PropertyFixture::new(evidence).await;
        let mut query = p.query(if case == "duplicate_link" {
            incidents_question()
        } else {
            selected_question()
        });
        query["snapshot_id"] = json!(invalid.snapshot);
        let code = match case {
            "missing_manifest" => "property_evidence_missing",
            "missing_document" => "document_not_found",
            "malformed_decimal" => "invalid_property_amount",
            "duplicate_invoice" => "ambiguous_invoice_revision",
            "duplicate_link" => "duplicate_incident_observation",
            _ => unreachable!(),
        };
        invalid
            .refuse_compile(query, StatusCode::BAD_REQUEST, code)
            .await;
    }
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn property_certification_is_snapshot_bound_withdrawn_and_gold_checked() {
    let p = PropertyFixture::new(synthetic_evidence()).await;
    let compiled = p.compile(p.query(selected_question())).await;
    p.authority.meaning_approve(&compiled).await;
    let before = p.authority.refusals().await;
    let (status, body) = p.execute(&compiled, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["code"], "query_certification_required");
    p.authority
        .assert_refusal_receipt(before, Some("query_certification_required"))
        .await;
    let same_source_other_snapshot =
        PropertyFixture::record_snapshot(&p.authority, synthetic_evidence()).await;
    let gold = selected_gold();
    let wrong_snapshot = p
        .reconciliation(
            &compiled,
            gold.clone(),
            gold.clone(),
            same_source_other_snapshot,
        )
        .await;
    let before = p.authority.refusals().await;
    let (status, body) = p
        .authority
        .request(
            &p.authority.path("certifications"),
            Some(&p.authority.reviewer),
            Fixture::certification_body(&compiled, &wrong_snapshot),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "source_snapshot_mismatch");
    p.authority
        .assert_refusal_receipt(before, Some("source_snapshot_mismatch"))
        .await;
    let mut wrong_gold = gold;
    wrong_gold[0]["answer"]["invoice_revisions"][0]["citation"]["locator"] =
        json!("synthetic discrepant hand-oracle locator");
    assert_eq!(
        wrong_gold[0]["answer"]["currency_totals"],
        selected_gold()[0]["answer"]["currency_totals"],
        "all numerical totals remain identical in this structural mismatch proof"
    );
    let evidence = p
        .reconciliation(&compiled, wrong_gold.clone(), wrong_gold, p.snapshot)
        .await;
    let certificate = p.authority.certify_evidence(&compiled, &evidence).await;
    let (status, body) = p.execute(&compiled, Some(certificate)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "authoritative_result_mismatch");
    p.authority.assert_execution_receipt(&body, "refused").await;
    let (status, body) = p
        .authority
        .request(
            &p.authority
                .path(&format!("certifications/{certificate}/deprecate")),
            Some(&p.authority.reviewer),
            json!({"note":"Withdraw this synthetic hand oracle after observing its mismatch."}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let before = p.authority.refusals().await;
    let (status, body) = p.execute(&compiled, Some(certificate)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["code"], "query_certification_deprecated");
    p.authority
        .assert_refusal_receipt(before, Some("query_certification_deprecated"))
        .await;
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn property_private_or_synthetic_five_question_replay() {
    let synthetic = json!({"property_evidence":synthetic_evidence(),"cases":[
        {"case_key":"selected-invoices","query":selected_question(),"expected_rows":selected_gold()},
        {"case_key":"paid-invoice","query":paid_question(),"expected_rows":paid_gold()},
        {"case_key":"missing-annex","query":missing_annex_question(),"refusal":{"status":400,"code":"heating_annex_evidence_missing"}},
        {"case_key":"dated-intercom","query":intercom_question("2026-05-31"),"expected_rows":intercom_gold(true)},
        {"case_key":"incident-associations","query":incidents_question(),"expected_rows":incidents_gold()}
    ]});
    let input = PropertyFixture::private_or_synthetic_input(synthetic).await;
    let p = PropertyFixture::new(input["property_evidence"].clone()).await;
    let fixture_kind = if std::env::var_os("HSM_ENTICY_PROPERTY_FIXTURE").is_some() {
        "private_manifest"
    } else {
        "synthetic_fallback"
    };
    for case in input["cases"].as_array().unwrap() {
        assert!(case["case_key"].as_str().is_some_and(|key| !key.is_empty()));
        let mut query = if case["query"].get("model").is_some() {
            case["query"].clone()
        } else {
            p.query(case["query"].clone())
        };
        query["snapshot_id"] = json!(p.snapshot);
        if let Some(refusal) = case.get("refusal") {
            assert!(case.get("expected_rows").is_none());
            let (status, body) = p
                .refuse_compile(
                    query,
                    StatusCode::from_u16(
                        u16::try_from(refusal["status"].as_u64().unwrap()).unwrap(),
                    )
                    .unwrap(),
                    refusal["code"].as_str().unwrap(),
                )
                .await;
            println!(
                "\nHSM_PROPERTY_HTTP_CASE {}",
                json!({"fixture_kind":fixture_kind,
                "authority":"owned_synthetic_fixture","case_key":case["case_key"],
                "status":status.as_u16(),"code":body["code"],"body":body})
            );
        } else {
            let gold = &case["expected_rows"];
            assert!(!gold.as_array().unwrap().is_empty());
            let compiled = p.compile(query).await;
            let certificate = p.certify(&compiled, gold.clone()).await;
            let (status, body) = p.assert_answer(&compiled, certificate, gold).await;
            println!(
                "\nHSM_PROPERTY_HTTP_CASE {}",
                json!({"fixture_kind":fixture_kind,
                "authority":"owned_synthetic_fixture","case_key":case["case_key"],
                "status":status.as_u16(),"body":body,
                "query_key":compiled["candidate"]["query_definition"]["query_key"],
                "model_digest":compiled["candidate"]["model_digest"],"certificate_id":certificate})
            );
        }
    }
}
