//! Governed compiler acceptance through the served router and real admission.
//!
//! Run only with scripts/company-os-governed-analytics-http-test.sh. Every test
//! uses its own company in a process-owned, role-separated PostgreSQL fixture.

use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    Router,
};
use chrono::{Duration, Utc};
use hyper_stigmergy::{
    company_os::{
        work_package_governance::{hash_principal_token, PRINCIPAL_TOKEN_HEADER},
        CompanyDatabasePools,
    },
    console::{console_router, ConsoleState},
};
use serde_json::{json, Value};
use sqlx::{postgres::PgConnectOptions, postgres::PgPoolOptions, PgPool};
use std::{path::PathBuf, str::FromStr};
use tower::ServiceExt;
use uuid::Uuid;

const BEARER: &str = "governed-analytics-private-http-fixture";
const REFUSAL_ACTIONS: [&str; 3] = [
    "tool_admission_refused",
    "company_mutation_refused",
    "human_approval_admission_refused",
];

#[path = "governed_analytics_http/fixture.rs"]
mod fixture;
use fixture::Fixture;

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn missing_principal_is_refused_and_ledgered() {
    let f = Fixture::new().await;
    let before = f.refusals().await;
    let (status, body) = f
        .request(
            &f.path("compile"),
            None,
            json!({"source_id":f.source,"query":f.query}),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    f.assert_refusal_receipt(before, None).await;
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn foreign_source_and_tenant_override_are_refused_and_ledgered() {
    let f = Fixture::new().await;
    let before = f.refusals().await;
    let (status, body) = f
        .request(
            &f.path("compile"),
            Some(&f.worker),
            json!({"source_id":f.foreign_source,"query":f.query}),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    f.assert_refusal_receipt(before, Some("business_source_not_found"))
        .await;
    let before = f.refusals().await;
    let (status, body) = f.request(&f.path("compile"), Some(&f.worker), json!({"source_id":f.source,"query":f.query,"context":{"company_id":f.foreign_company,"source_id":f.foreign_source}})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    f.assert_refusal_receipt(before, Some("invalid_compile_request"))
        .await;
    let before = f.refusals().await;
    let foreign_path = format!(
        "/api/company/companies/{}/governed-analytics/compile",
        f.foreign_company
    );
    let (status, body) = f
        .request(
            &foreign_path,
            Some(&f.worker),
            json!({"source_id":f.foreign_source,"query":f.query}),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    f.assert_refusal_receipt(before, None).await;
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn scoped_worker_cannot_approve_a_draft() {
    let f = Fixture::new().await;
    let compiled = f.compile(f.query.clone()).await;
    let before = f.refusals().await;
    let (status, body) = f.request(&f.review_path(&compiled), Some(&f.worker), json!({"decision":"approved","rationale":"Worker must not acquire approval authority.","meaning_attestation":Fixture::meaning_attestation(&compiled)})).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    f.assert_refusal_receipt(before, Some("approval_human_membership_required"))
        .await;
    let approvals: i64 = sqlx::query_scalar("SELECT count(*) FROM company_analytics_query_approval_events WHERE version_id=$1 AND status='approved'")
        .bind(Uuid::parse_str(compiled["version_id"].as_str().unwrap()).unwrap()).fetch_one(&f.admin).await.unwrap();
    assert_eq!(approvals, 0);
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn draft_refuses_execution_then_human_approval_establishes_metrics() {
    let f = Fixture::new().await;
    for (metric, expected, unit) in [
        ("order_count", "5", "orders"),
        ("recorded_amount_total", "100", "USD"),
        ("recorded_amount_average", "20", "USD/order"),
    ] {
        let mut query = f.query.clone();
        query["metric"] = json!(metric);
        let compiled = f.compile(query).await;
        let before = f.refusals().await;
        let (status, body) = f.execute(&compiled, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{metric}: {body}");
        f.assert_refusal_receipt(before, Some("approved_query_not_found"))
            .await;
        f.approve(&compiled).await;
        let (status, body) = f.execute(&compiled, None).await;
        assert_eq!(status, StatusCode::OK, "{metric}: {body}");
        assert_eq!(body["rows"].as_array().unwrap().len(), 1, "{metric}");
        assert_eq!(
            body["rows"][0]["value"].as_str(),
            Some(expected),
            "{metric}"
        );
        assert_eq!(body["semantic_context"]["units"]["value"], unit, "{metric}");
        assert_eq!(body["safeguards"]["max_rows"], 500, "{metric}");
        assert_eq!(body["safeguards"]["statement_timeout_enforced"], true);
        f.assert_execution_receipt(&body, "validated").await;
    }
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn recompiling_changed_bindings_preserves_version_and_approval_lifecycle() {
    let f = Fixture::new().await;
    let mut query = f.query.clone();
    query["status"] = json!("paid");
    let first = f.compile(query.clone()).await;
    query["status"] = json!("pending");
    query["recorded_from"] = json!((Utc::now() - Duration::days(3)).to_rfc3339());
    query["recorded_to"] = json!((Utc::now() + Duration::days(2)).to_rfc3339());
    let second = f.compile(query.clone()).await;
    for key in ["definition_id", "version_id"] {
        assert_eq!(first[key], second[key], "changed binding must reuse {key}");
    }
    assert_eq!(second["candidate"]["parameters"]["status"], "pending");
    assert_eq!(
        second["candidate"]["parameters"]["recorded_from"],
        query["recorded_from"]
    );
    f.approve(&first).await;
    query["status"] = json!("paid");
    let (status, third) = f
        .request(
            &f.path("compile"),
            Some(&f.worker),
            json!({"source_id":f.source,"query":query}),
        )
        .await;
    assert!(status.is_success(), "recompile HTTP {status}: {third}");
    assert_eq!(third["status"], "approved");
    for key in ["definition_id", "version_id"] {
        assert_eq!(first[key], third[key], "recompile must preserve {key}");
    }
    let lifecycle: Vec<String> = sqlx::query_scalar(
        "SELECT array_agg(status ORDER BY sequence) FROM company_analytics_query_approval_events WHERE company_id=$1 AND version_id=$2",
    )
    .bind(f.company)
    .bind(Uuid::parse_str(first["version_id"].as_str().unwrap()).unwrap())
    .fetch_one(&f.admin)
    .await
    .unwrap();
    assert_eq!(lifecycle, vec!["draft", "approved"]);
    let before = f.refusals().await;
    let (status, body) = f.execute(&third, None).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "new bindings need a new certificate: {body}"
    );
    f.assert_refusal_receipt(before, Some("query_certification_required"))
        .await;
    let original_certificate = f.execution_body(&first, None)["certificate_id"].clone();
    let mut stale_binding = f.execution_body(&third, None);
    stale_binding["certificate_id"] = original_certificate.clone();
    let before = f.refusals().await;
    let (status, body) = f
        .request(&f.path("query"), Some(&f.worker), stale_binding)
        .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "old certificate must not cover new bindings: {body}"
    );
    f.assert_refusal_receipt(before, Some("query_certification_binding_mismatch"))
        .await;
    f.certify_rows(&third, Fixture::baseline_rows(&third)).await;
    assert_ne!(
        original_certificate,
        f.execution_body(&third, None)["certificate_id"]
    );
    let (status, body) = f.execute(&third, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["rows"][0]["value"], "5");
    f.assert_execution_receipt(&body, "validated").await;
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn human_can_retire_after_policy_withdrawal_and_execution_is_refused() {
    let f = Fixture::new().await;
    let compiled = f.compile(f.query.clone()).await;
    f.approve(&compiled).await;
    f.policy("order", "external_report", "deny").await;
    let (status, body) = f
        .request(
            &f.review_path(&compiled),
            Some(&f.reviewer),
            json!({"decision":"retired","rationale":"Withdraw the approved query after source-use policy was revoked."}),
        )
        .await;
    assert!(status.is_success(), "retirement HTTP {status}: {body}");
    let lifecycle: Vec<String> = sqlx::query_scalar(
        "SELECT array_agg(status ORDER BY sequence) FROM company_analytics_query_approval_events WHERE company_id=$1 AND version_id=$2",
    )
    .bind(f.company)
    .bind(Uuid::parse_str(compiled["version_id"].as_str().unwrap()).unwrap())
    .fetch_one(&f.admin)
    .await
    .unwrap();
    assert_eq!(lifecycle, vec!["draft", "approved", "retired"]);
    let before = f.refusals().await;
    let (status, body) = f.execute(&compiled, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    f.assert_refusal_receipt(before, Some("approved_query_not_found"))
        .await;
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn default_compiler_execution_preserves_more_than_100_groups() {
    let f = Fixture::new().await;
    sqlx::query("WITH customers AS (INSERT INTO company_customers(company_id,source_id,external_id,external_ref,name,segment) SELECT $1,$2,'group-'||n,'group-'||n,'fixture customer','group-'||n FROM generate_series(1,130) n RETURNING id,company_id,source_id,external_id,segment) INSERT INTO company_customer_source_records(company_id,customer_id,source_id,external_id,segment) SELECT company_id,id,source_id,external_id,segment FROM customers")
        .bind(f.company).bind(f.source).execute(&f.admin).await.unwrap();
    sqlx::query("INSERT INTO company_orders(company_id,source_id,external_id,customer_external_id,status,total_amount,currency,created_at,last_seen_at) SELECT $1,$2,'group-order-'||n,'group-'||n,'paid',1,'USD',now()-interval '1 hour',now() FROM generate_series(1,130) n")
        .bind(f.company).bind(f.source).execute(&f.admin).await.unwrap();
    let mut query = f.query.clone();
    query["metric"] = json!("recorded_amount_total");
    query["dimensions"] = json!(["customer_segment"]);
    let compiled = f.compile(query).await;
    let mut gold = vec![
        json!({"dimensions":{"customer_segment":null},"value":"40"}),
        json!({"dimensions":{"customer_segment":"premium"},"value":"30"}),
        json!({"dimensions":{"customer_segment":"standard"},"value":"30"}),
    ];
    for n in 1..=130 {
        gold.push(json!({"dimensions":{"customer_segment":format!("group-{n}")},"value":"1"}));
    }
    f.approve_rows(&compiled, json!(gold)).await;
    let (status, body) = f.execute(&compiled, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let rows = body["rows"].as_array().unwrap();
    assert_eq!(
        rows.len(),
        133,
        "default executor limit must not truncate compiler groups"
    );
    let actual: std::collections::BTreeMap<_, _> = rows
        .iter()
        .map(|row| {
            (
                row["customer_segment"].as_str().map(str::to_owned),
                row["value"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let expected: std::collections::BTreeMap<_, _> = gold
        .iter()
        .map(|row| {
            (
                row["dimensions"]["customer_segment"]
                    .as_str()
                    .map(str::to_owned),
                row["value"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        actual, expected,
        "all 133 groups must equal independent hand-computed rows"
    );
    f.assert_execution_receipt(&body, "validated").await;
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn secondary_customer_namespace_preserves_segments_and_order_grain() {
    let f = Fixture::new().await;
    let primary_source: Uuid = sqlx::query_scalar("INSERT INTO company_business_sources(company_id,source_kind,name,status) VALUES($1,'crm','canonical primary fixture','healthy') RETURNING id")
        .bind(f.company).fetch_one(&f.admin).await.unwrap();
    let customer: Uuid = sqlx::query_scalar("UPDATE company_customers SET source_id=$2,external_id='primary-alpha',segment='canonical-primary' WHERE company_id=$1 AND external_ref='alpha' RETURNING id")
        .bind(f.company).bind(primary_source).fetch_one(&f.admin).await.unwrap();
    sqlx::query("UPDATE company_customer_source_records SET segment='secondary-premium' WHERE company_id=$1 AND source_id=$2 AND external_id='alpha'")
        .bind(f.company).bind(f.source).execute(&f.admin).await.unwrap();
    sqlx::query("INSERT INTO company_customer_source_records(company_id,customer_id,source_id,external_id,segment) VALUES($1,$2,$3,'alpha','primary-only')")
        .bind(f.company).bind(customer).bind(primary_source).execute(&f.admin).await.unwrap();
    for (metric, principal, expected) in [
        ("order_count", &f.reviewer, ["2", "1", "2"]),
        ("recorded_amount_total", &f.worker, ["30", "30", "40"]),
    ] {
        let mut query = f.query.clone();
        query["metric"] = json!(metric);
        query["dimensions"] = json!(["customer_segment"]);
        let compiled = f.compile(query).await;
        f.approve_rows(
            &compiled,
            json!([
                {"dimensions":{"customer_segment":"secondary-premium"},"value":expected[0]},
                {"dimensions":{"customer_segment":"standard"},"value":expected[1]},
                {"dimensions":{"customer_segment":null},"value":expected[2]},
            ]),
        )
        .await;
        // Human execution also exercises non-agent classification on the real
        // read-only lane; it must not require endpoint/config access.
        let (status, body) = f
            .request(
                &f.path("query"),
                Some(principal),
                f.execution_body(&compiled, None),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{metric}: {body}");
        let rows = body["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 3, "{metric}: {body}");
        let actual: std::collections::BTreeMap<_, _> = rows
            .iter()
            .map(|row| {
                (
                    row["customer_segment"].as_str().map(str::to_owned),
                    row["value"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        assert_eq!(
            actual,
            std::collections::BTreeMap::from([
                (
                    Some("secondary-premium".to_string()),
                    expected[0].to_owned()
                ),
                (Some("standard".to_string()), expected[1].to_owned()),
                (None, expected[2].to_owned()),
            ]),
            "{metric}: source mirror must determine the segment without fanout"
        );
        f.assert_execution_receipt(&body, "validated").await;
    }
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn explicit_lower_execution_limit_is_refused_and_ledgered() {
    let f = Fixture::new().await;
    let compiled = f.compile(f.query.clone()).await;
    f.approve(&compiled).await;
    let before = f.refusals().await;
    let (status, body) = f.execute(&compiled, Some(100)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    f.assert_refusal_receipt(before, Some("compiler_execution_limit_required"))
        .await;
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn missing_allow_and_wildcard_deny_block_compilation() {
    let f = Fixture::new().await;
    sqlx::query("DELETE FROM company_business_data_policy_heads WHERE company_id=$1 AND scope_kind='analysis'")
        .bind(f.company).execute(&f.admin).await.unwrap();
    let before = f.refusals().await;
    let (status, body) = f
        .request(
            &f.path("compile"),
            Some(&f.worker),
            json!({"source_id":f.source,"query":f.query}),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    f.assert_refusal_receipt(before, Some("business_data_policy_required"))
        .await;
    f.policy("analysis", "external_report", "allow").await;
    f.policy("order", "*", "deny").await;
    let before = f.refusals().await;
    let (status, body) = f
        .request(
            &f.path("compile"),
            Some(&f.worker),
            json!({"source_id":f.source,"query":f.query}),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    f.assert_refusal_receipt(before, Some("business_data_policy_denied"))
        .await;
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn revoked_policy_blocks_an_already_approved_query() {
    let f = Fixture::new().await;
    let compiled = f.compile(f.query.clone()).await;
    f.approve(&compiled).await;
    f.policy("order", "external_report", "deny").await;
    let before = f.refusals().await;
    let (status, body) = f.execute(&compiled, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    f.assert_refusal_receipt(before, Some("business_data_policy_denied"))
        .await;
    let receipts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_analytics_query_execution_receipts WHERE company_id=$1",
    )
    .bind(f.company)
    .fetch_one(&f.admin)
    .await
    .unwrap();
    assert_eq!(receipts, 0);
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn policy_withdrawn_during_computation_blocks_publication() {
    let f = Fixture::new().await;
    let compiled = f.compile(f.query.clone()).await;
    f.approve(&compiled).await;
    let before = f.refusals().await;
    let mut source_lock = f.admin.begin().await.unwrap();
    sqlx::query("LOCK TABLE company_orders IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *source_lock)
        .await
        .unwrap();

    let (execution, ()) = tokio::join!(f.execute(&compiled, None), async {
        // Observe the real source query waiting for our relation lock. At that
        // point its initial policy admission has completed; no timing guess or
        // test-only authorization seam is involved.
        tokio::time::timeout(std::time::Duration::from_secs(8), async {
            loop {
                let waiting: bool = sqlx::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE datname=current_database() AND usename='company_readonly_login' AND state='active' AND wait_event_type='Lock' AND query LIKE '%scoped_orders%')",
                )
                .fetch_one(&f.admin)
                .await
                .unwrap();
                if waiting {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        })
        .await
        .expect("read-only source query must reach the owned relation lock");
        f.policy("order", "external_report", "deny").await;
        source_lock.commit().await.unwrap();
    });
    let (status, body) = execution;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let code = body.get("reason_code").or_else(|| body.get("code"));
    assert_eq!(
        code.and_then(Value::as_str),
        Some("business_data_policy_denied")
    );
    f.assert_refusal_receipt(before, Some("business_data_policy_denied"))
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
        "withdrawn data use must publish no numerical receipt"
    );
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn statement_deadline_cancels_backend_before_source_lock_is_released() {
    let f = Fixture::new().await;
    let compiled = f.compile(f.query.clone()).await;
    f.approve(&compiled).await;
    let before = f.refusals().await;
    let mut source_lock = f.admin.begin().await.unwrap();
    sqlx::query("LOCK TABLE company_orders IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *source_lock)
        .await
        .unwrap();
    let body = f.execution_body(&compiled, None);
    let (finished, response_received) = tokio::sync::oneshot::channel();
    let request = async {
        let response = f
            .request_with_timeout(
                &f.path("query"),
                Some(&f.worker),
                body,
                std::time::Duration::from_secs(45),
            )
            .await;
        let _ = finished.send(());
        response
    };
    let control = async {
        let backend: i32 = tokio::time::timeout(std::time::Duration::from_secs(8), async {
            loop {
                let waiting: Option<i32> = sqlx::query_scalar("SELECT pid FROM pg_stat_activity WHERE datname=current_database() AND usename='company_readonly_login' AND state='active' AND wait_event_type='Lock' AND query LIKE '%scoped_orders%' LIMIT 1")
                    .fetch_optional(&f.admin).await.unwrap();
                if let Some(pid) = waiting { break pid; }
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        }).await.expect("actual read-only query must block on the owned source lock");
        response_received
            .await
            .expect("HTTP deadline response must complete");
        // Keep the source lock held: a client-only deadline must not leave
        // PostgreSQL executing or waiting for this lock after the response.
        let backend_stopped = tokio::time::timeout(std::time::Duration::from_secs(1), async {
            loop {
                let active: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE pid=$1 AND (state='active' OR wait_event_type='Lock'))")
                    .bind(backend).fetch_one(&f.admin).await.unwrap();
                if !active { break; }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        }).await.is_ok();
        source_lock.rollback().await.unwrap();
        backend_stopped
    };
    let ((status, body), backend_stopped) = tokio::join!(request, control);
    assert_eq!(
        status,
        StatusCode::GATEWAY_TIMEOUT,
        "{body}; backend_stopped={backend_stopped}"
    );
    assert_eq!(
        body.get("reason_code")
            .or_else(|| body.get("code"))
            .and_then(Value::as_str),
        Some("analytics_query_cancelled"),
        "{body}; backend_stopped={backend_stopped}"
    );
    assert!(
        backend_stopped,
        "deadline must stop the backend while the source lock remains held: {body}"
    );
    f.assert_refusal_receipt(before, Some("analytics_query_cancelled"))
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
        "timed-out computation must publish no numerical receipt"
    );
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn customer_policy_applies_only_when_the_relationship_is_used() {
    let f = Fixture::new().await;
    f.policy("customer", "external_report", "deny").await;
    let compiled = f.compile(f.query.clone()).await;
    f.approve(&compiled).await;
    let (status, body) = f.execute(&compiled, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["rows"][0]["value"], "5");
    f.assert_execution_receipt(&body, "validated").await;
    let mut query = f.query.clone();
    query["dimensions"] = json!(["customer_segment"]);
    let before = f.refusals().await;
    let (status, body) = f
        .request(
            &f.path("compile"),
            Some(&f.worker),
            json!({"source_id":f.source,"query":query}),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    f.assert_refusal_receipt(before, Some("business_data_policy_denied"))
        .await;
}

#[tokio::test]
#[ignore = "requires process-owned PostgreSQL fixture"]
async fn stale_or_missing_amount_results_have_refused_execution_receipts() {
    let f = Fixture::new().await;
    let mut query = f.query.clone();
    query["metric"] = json!("recorded_amount_total");
    let compiled = f.compile(query).await;
    f.approve(&compiled).await;
    sqlx::query(
        "UPDATE company_orders SET last_seen_at=now()-interval '3 days' WHERE company_id=$1",
    )
    .bind(f.company)
    .execute(&f.admin)
    .await
    .unwrap();
    let (status, body) = f.execute(&compiled, None).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    f.assert_execution_receipt(&body, "refused").await;
    sqlx::query("UPDATE company_orders SET last_seen_at=now(),total_amount=NULL WHERE company_id=$1 AND external_id='one'")
        .bind(f.company).execute(&f.admin).await.unwrap();
    let (status, body) = f.execute(&compiled, None).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    f.assert_execution_receipt(&body, "refused").await;
}

#[path = "governed_analytics_http/registry.rs"]
mod registry;

#[path = "governed_analytics_http/certifications.rs"]
mod certifications;

#[path = "governed_analytics_http/property_fixture.rs"]
mod property_fixture;

#[path = "governed_analytics_http/property.rs"]
mod property;

#[path = "governed_analytics_http/graphql.rs"]
mod graphql;

#[path = "governed_analytics_http/retained_fixture.rs"]
mod retained_fixture;

#[path = "governed_analytics_http/retained.rs"]
mod retained;

#[path = "governed_analytics_http/curation.rs"]
mod curation;
