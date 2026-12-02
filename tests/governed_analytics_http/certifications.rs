use super::*;

fn assert_code(body: &Value, expected: &str) {
    assert_eq!(
        body.get("reason_code")
            .or_else(|| body.get("code"))
            .and_then(Value::as_str),
        Some(expected),
        "{body}"
    );
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn compiled_meaning_without_instance_certificate_refuses_execution() {
    let f = Fixture::new().await;
    let compiled = f.compile(f.query.clone()).await;
    f.meaning_approve(&compiled).await;
    let before = f.refusals().await;
    let (status, body) = f.execute(&compiled, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_code(&body, "query_certification_required");
    f.assert_refusal_receipt(before, Some("query_certification_required"))
        .await;
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn scoped_worker_cannot_certify_asserted_gold() {
    let f = Fixture::new().await;
    let compiled = f.compile(f.query.clone()).await;
    f.meaning_approve(&compiled).await;
    let gold = Fixture::baseline_rows(&compiled);
    let evidence = f.seed_reconciliation(&compiled, gold.clone(), gold).await;
    let before = f.refusals().await;
    let (status, body) = f
        .request(
            &f.path("certifications"),
            Some(&f.worker),
            Fixture::certification_body(&compiled, &evidence),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_code(&body, "approval_human_membership_required");
    f.assert_refusal_receipt(before, Some("approval_human_membership_required"))
        .await;
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_analytics_query_certifications WHERE company_id=$1",
    )
    .bind(f.company)
    .fetch_one(&f.admin)
    .await
    .unwrap();
    assert_eq!(count, 0, "a tools principal must not issue a certificate");
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn certification_rejects_changed_bindings_superseded_evidence_and_unequal_gold() {
    let f = Fixture::new().await;
    let compiled = f.compile(f.query.clone()).await;
    f.meaning_approve(&compiled).await;
    for (case, status_expected, code) in [
        (
            "changed_parameters",
            StatusCode::CONFLICT,
            "reconciliation_measurements_invalid",
        ),
        (
            "superseded_evidence",
            StatusCode::CONFLICT,
            "reconciliation_not_current",
        ),
        (
            "unequal_gold",
            StatusCode::CONFLICT,
            "reconciliation_values_mismatch",
        ),
        (
            "unacknowledged_asserted",
            StatusCode::BAD_REQUEST,
            "asserted_source_evidence_ack_required",
        ),
    ] {
        let observed = Fixture::baseline_rows(&compiled);
        let expected = if case == "unequal_gold" {
            json!([{"dimensions":{},"value":"6"}])
        } else {
            observed.clone()
        };
        let evidence = f.seed_reconciliation(&compiled, expected, observed).await;
        let mut request = Fixture::certification_body(&compiled, &evidence);
        if case == "changed_parameters" {
            request["parameters"]["recorded_from"] =
                json!((Utc::now() - Duration::days(3)).to_rfc3339());
        } else if case == "superseded_evidence" {
            f.advance_reconciliation(&evidence).await;
        } else if case == "unacknowledged_asserted" {
            request["acknowledge_asserted_evidence"] = json!(false);
        }
        let before = f.refusals().await;
        let (status, body) = f
            .request(&f.path("certifications"), Some(&f.reviewer), request)
            .await;
        assert_eq!(status, status_expected, "{case}: {body}");
        assert_code(&body, code);
        f.assert_refusal_receipt(before, Some(code)).await;
    }
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_analytics_query_certifications WHERE company_id=$1",
    )
    .bind(f.company)
    .fetch_one(&f.admin)
    .await
    .unwrap();
    assert_eq!(
        count, 0,
        "invalid evidence must never produce a certificate"
    );
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn certified_result_mismatch_records_refused_execution() {
    let f = Fixture::new().await;
    let compiled = f.compile(f.query.clone()).await;
    f.approve(&compiled).await;
    sqlx::query("INSERT INTO company_orders(company_id,source_id,external_id,status,total_amount,currency,created_at,last_seen_at) VALUES($1,$2,'sixth-after-certification','paid',10,'USD',now()-interval '1 hour',now())")
        .bind(f.company).bind(f.source).execute(&f.admin).await.unwrap();
    let (status, body) = f.execute(&compiled, None).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_code(&body, "authoritative_result_mismatch");
    f.assert_execution_receipt(&body, "refused").await;
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn human_deprecation_prevents_certificate_reuse() {
    let f = Fixture::new().await;
    let compiled = f.compile(f.query.clone()).await;
    f.approve(&compiled).await;
    let certificate = f.execution_body(&compiled, None)["certificate_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, body) = f
        .request(
            &f.path(&format!("certifications/{certificate}/deprecate")),
            Some(&f.reviewer),
            json!({"note":"Withdraw this independent synthetic hand-oracle certification."}),
        )
        .await;
    assert!(
        status.is_success(),
        "certificate deprecation HTTP {status}: {body}"
    );
    let before = f.refusals().await;
    let (status, body) = f.execute(&compiled, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_code(&body, "query_certification_deprecated");
    f.assert_refusal_receipt(before, Some("query_certification_deprecated"))
        .await;
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn contract_discloses_meaning_and_governed_profile_refuses_legacy_sql() {
    struct RestoreProfile(Option<std::ffi::OsString>);
    impl Drop for RestoreProfile {
        fn drop(&mut self) {
            match &self.0 {
                Some(value) => std::env::set_var("HSM_COMPANY_OS_DEPLOYMENT_PROFILE", value),
                None => std::env::remove_var("HSM_COMPANY_OS_DEPLOYMENT_PROFILE"),
            }
        }
    }
    let f = Fixture::new().await;
    let _restore = RestoreProfile(std::env::var_os("HSM_COMPANY_OS_DEPLOYMENT_PROFILE"));
    let compiled = f.compile(f.query.clone()).await;
    f.meaning_approve(&compiled).await;
    let contract_path = f
        .review_path(&compiled)
        .trim_end_matches("/review")
        .to_owned()
        + "/contract";
    let (status, contract) = f.get(&contract_path, Some(&f.worker)).await;
    assert_eq!(status, StatusCode::OK, "{contract}");
    assert_eq!(
        contract["model_digest"],
        compiled["candidate"]["model_digest"]
    );
    assert!(contract["semantic_manifest"].is_object(), "{contract}");
    assert_eq!(contract["meaning_status"], "human_attested", "{contract}");
    assert!(contract["parameter_schema"].is_object() && contract["result_schema"].is_object());
    let owner: String = sqlx::query_scalar("SELECT created_by FROM company_analytics_query_approval_events WHERE company_id=$1 AND version_id=$2 ORDER BY sequence DESC LIMIT 1")
        .bind(f.company).bind(Uuid::parse_str(compiled["version_id"].as_str().unwrap()).unwrap())
        .fetch_one(&f.admin).await.unwrap();
    assert_eq!(contract["meaning_certification"]["certified_by"], owner);
    Fixture::assert_metadata_only(&contract);
    let legacy = f.seed_existing_legacy_approval().await;
    let (status, body) = f.execute(&legacy, None).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "operational legacy compatibility: {body}"
    );
    assert_eq!(
        body["schema"],
        "hsm.company_os.governed_analytics.result.v1"
    );
    assert_eq!(body["rows"][0]["value"], 5);
    f.assert_execution_receipt(&body, "validated").await;
    std::env::set_var("HSM_COMPANY_OS_DEPLOYMENT_PROFILE", "governed-analytics");
    let before = f.refusals().await;
    let (status, body) = f.execute(&legacy, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_code(&body, "certified_compiled_query_required");
    f.assert_refusal_receipt(before, Some("certified_compiled_query_required"))
        .await;
}
