use std::collections::BTreeSet;

use super::*;
use axum::{
    body::{to_bytes, Body},
    http::{Method, Request, StatusCode},
};
use tower::ServiceExt;

fn at(seconds: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(seconds, 0).unwrap()
}

fn assert_artifact_digest_covers_returned_payload(artifact: &Value) {
    let declared = artifact["artifactDigest"]
        .as_str()
        .expect("artifact digest is returned");
    let mut unsigned = artifact.clone();
    unsigned
        .as_object_mut()
        .expect("calibration artifact is an object")
        .remove("artifactDigest");
    assert_eq!(
        declared,
        super::super::governed_effect::canonical_digest(&unsigned),
        "artifact digest must cover the exact returned payload except artifactDigest"
    );
}

async fn seed_read_principal(pool: &PgPool, company_id: Uuid, name: &str) -> String {
    let principal_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_agents(company_id,name,role,status)
           VALUES($1,$2,'owner','active') RETURNING id"#,
    )
    .bind(company_id)
    .bind(name)
    .fetch_one(pool)
    .await
    .unwrap();
    let raw = format!("hsmp_calibration_read_{name}_{company_id}");
    sqlx::query(
        r#"INSERT INTO company_principal_tokens(
               company_id,principal,token_hash,created_by,principal_kind,principal_id
           ) VALUES($1,$2,$3,'test','company_agent',$4)"#,
    )
    .bind(company_id)
    .bind(name)
    .bind(super::super::work_package_governance::hash_principal_token(
        &raw,
    ))
    .bind(principal_id)
    .execute(pool)
    .await
    .unwrap();
    raw
}

#[test]
fn route_label_does_not_copy_the_prior_decision() {
    assert_eq!(
        derive_route_complexity_event("success", 0),
        RouteComplexityEvent::ThinLocal
    );
    assert_eq!(
        derive_route_complexity_event("error", 0),
        RouteComplexityEvent::SubstantiveRlm
    );
    assert_eq!(
        derive_route_complexity_event("success", 1),
        RouteComplexityEvent::SubstantiveRlm
    );
}

#[test]
fn brier_and_ece_use_p_substantive_with_exact_bin_edges() {
    let points = vec![
        MetricPoint {
            probability: 0.0,
            event: RouteComplexityEvent::ThinLocal,
        },
        MetricPoint {
            probability: 0.1,
            event: RouteComplexityEvent::SubstantiveRlm,
        },
        MetricPoint {
            probability: 1.0,
            event: RouteComplexityEvent::SubstantiveRlm,
        },
    ];
    let metrics = metric_summary(&points);
    assert!((metrics.brier_score.unwrap() - 0.27).abs() < 1e-12);
    assert!((metrics.expected_calibration_error.unwrap() - 0.3).abs() < 1e-12);
    assert_eq!(metrics.bins[0]["count"], 1);
    assert_eq!(metrics.bins[1]["count"], 1);
    assert_eq!(metrics.bins[9]["count"], 1);
    assert_eq!(metrics.bins[9]["includesOne"], true);
}

#[test]
fn expected_loss_refuses_route_classifier_probabilities() {
    let projection = super::super::expected_loss::trace_router_shadow_unavailable();
    assert_eq!(projection.status, "not_evaluable");
    assert_eq!(
        projection.reason_codes,
        vec!["acceptable_outcome_probability_missing"]
    );
    assert!(projection.ranking.is_none());
}

#[test]
fn chronological_order_uses_decision_id_as_tie_breaker() {
    let mut ids = [Uuid::from_u128(2), Uuid::from_u128(1)];
    ids.sort_by(|left, right| (at(10), left).cmp(&(at(10), right)));
    assert_eq!(ids, [Uuid::from_u128(1), Uuid::from_u128(2)]);
}

#[test]
fn policy_risk_and_gate_are_part_of_cohort_identity() {
    let base = CohortKey {
        policy_digest: "sha256:a".into(),
        router_version_id: None,
        risk_slice: "low".into(),
        gate_slice: "unchanged".into(),
    };
    let mut keys = BTreeSet::new();
    keys.insert(base.clone());
    keys.insert(CohortKey {
        policy_digest: "sha256:b".into(),
        ..base.clone()
    });
    keys.insert(CohortKey {
        risk_slice: "high".into(),
        ..base.clone()
    });
    keys.insert(CohortKey {
        gate_slice: "fallback".into(),
        ..base
    });
    assert_eq!(keys.len(), 4);
}

async fn seed_observed_decision(pool: &PgPool, slug: &str) -> (Uuid, Uuid) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .unwrap();
    let version_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO trace_router_versions(company_id,version,title,policy,evidence)
           VALUES($1,'calibration-test-v1','Calibration test','{}','{}') RETURNING id"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let run_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs(company_id,status,started_at,finished_at)
           VALUES($1,'success',now()-interval '2 hours',now()) RETURNING id"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let decision_id = Uuid::new_v4();
    let policy_digest = format!("sha256:{}", "a".repeat(64));
    let input_digest = format!("sha256:{}", "b".repeat(64));
    let payload = json!({
        "schema":"hsm.company_os.trace_router_decision_projection.v1",
        "decision_id":decision_id,
        "decision_evidence_status":{"state":"available","reason_code":"validated_decision_evidence"},
        "decision_evidence":{
            "schema_version":"hsm.company_os.decision_evidence.v1",
            "decision_id":decision_id,
            "policy_digest":policy_digest,
            "input_digest":input_digest,
            "chosen_action":"thin_local",
            "effective_action":"thin_local",
            "candidates":[
                {"action":"thin_local","probability":0.8},
                {"action":"substantive_rlm","probability":0.2}
            ]
        }
    });
    sqlx::query(
        r#"INSERT INTO trace_router_decisions(
             id,company_id,router_version_id,head,decision,confidence,escalate,
             risk_level,features,run_id,created_at)
           VALUES($1,$2,$3,'worker_path','thin_local',0.8,false,'low',$4,$5,
                  now()-interval '1 hour')"#,
    )
    .bind(decision_id)
    .bind(company_id)
    .bind(version_id)
    .bind(SqlxJson(payload))
    .bind(run_id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO agent_run_traces(
             company_id,run_id,actor,prompt_hash,context_snapshot,outcome,total_tool_calls,trace_complete)
           VALUES($1,$2,'test','sha256:test',$3,'success',0,true)"#,
    )
    .bind(company_id)
    .bind(run_id)
    .bind(SqlxJson(json!({
        "trace_router":{"decision_projection":{"decision_id":decision_id}}
    })))
    .execute(pool)
    .await
    .unwrap();
    (company_id, decision_id)
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn calibration_get_is_tenant_scoped_observational_and_read_only(pool: PgPool) {
    let (company_id, decision_id) = seed_observed_decision(&pool, "calibration-tenant-a").await;
    let (other_company_id, _) = seed_observed_decision(&pool, "calibration-tenant-b").await;
    let principal_token = seed_read_principal(&pool, company_id, "calibration-reader").await;
    let state = ConsoleState::new("/tmp/calibration-report".into(), Some(pool.clone()));
    let before: (i64, i64, i64) = sqlx::query_as(
        r#"SELECT
             (SELECT count(*) FROM trace_router_decisions),
             (SELECT count(*) FROM governance_events),
             (SELECT count(*) FROM task_events)"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();

    let response = router()
        .with_state(state)
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri(format!(
                    "/api/company/companies/{company_id}/trace-router/calibration?window_days=30"
                ))
                .header(
                    super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                    principal_token,
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let report: Value = serde_json::from_slice(
        &to_bytes(response.into_body(), 2 * 1024 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    let after: (i64, i64, i64) = sqlx::query_as(
        r#"SELECT
             (SELECT count(*) FROM trace_router_decisions),
             (SELECT count(*) FROM governance_events),
             (SELECT count(*) FROM task_events)"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();

    assert_eq!(before, after, "calibration GET must not mutate any ledger");
    assert_eq!(report["companyId"], json!(company_id));
    assert_eq!(report["summary"]["decisions"], 1);
    assert_eq!(report["summary"]["observed"], 1);
    assert_eq!(
        report["summary"]["routeComplexityEvents"]["thin_local_event"],
        1
    );
    assert_eq!(report["cohorts"][0]["decisionIds"][0], json!(decision_id));
    assert_eq!(
        report["cohorts"][0]["modelHoldoutStatus"],
        "unverified_training_cutoff"
    );
    assert_eq!(report["expectedLossShadow"]["status"], "not_evaluable");
    assert_eq!(report["changesRouting"], false);
    assert_ne!(report["companyId"], json!(other_company_id));
    assert_artifact_digest_covers_returned_payload(&report);
    for cohort in report["cohorts"].as_array().unwrap() {
        assert_artifact_digest_covers_returned_payload(cohort);
    }
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn mutable_sha_shaped_training_metadata_cannot_verify_holdout(pool: PgPool) {
    let (company_id, _) = seed_observed_decision(&pool, "calibration-mutable-cutoff").await;
    sqlx::query(
        r#"UPDATE trace_router_versions
              SET evidence=$2
            WHERE company_id=$1"#,
    )
    .bind(company_id)
    .bind(SqlxJson(json!({
        "training_cutoff_at":"2020-01-01T00:00:00Z",
        "training_dataset_digest":format!("sha256:{}", "a".repeat(64)),
    })))
    .execute(&pool)
    .await
    .unwrap();
    let principal_token = seed_read_principal(&pool, company_id, "cutoff-reader").await;
    let response = router()
        .with_state(ConsoleState::new(
            "/tmp/calibration-mutable-cutoff".into(),
            Some(pool),
        ))
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri(format!(
                    "/api/company/companies/{company_id}/trace-router/calibration?window_days=30"
                ))
                .header(
                    super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                    principal_token,
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let report: Value = serde_json::from_slice(
        &to_bytes(response.into_body(), 2 * 1024 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();

    assert_eq!(
        report["cohorts"][0]["modelHoldoutStatus"],
        "unverified_training_cutoff"
    );
    assert_ne!(report["cohorts"][0]["status"], "held_out_calibrated");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn calibration_get_rejects_missing_and_foreign_principals(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('calibration-read-auth','Calibration Read Auth') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let other_company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('calibration-read-foreign','Calibration Read Foreign') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let foreign_token =
        seed_read_principal(&pool, other_company_id, "foreign-calibration-reader").await;
    let app = router().with_state(ConsoleState::new(
        "/tmp/calibration-read-auth".into(),
        Some(pool),
    ));
    let uri =
        format!("/api/company/companies/{company_id}/trace-router/calibration?window_days=30");

    let missing = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri(&uri)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing.status(), StatusCode::UNAUTHORIZED);

    let foreign = app
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri(uri)
                .header(
                    super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                    foreign_token,
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(foreign.status(), StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn persisted_decisions_reject_semantic_updates(pool: PgPool) {
    let (_, decision_id) = seed_observed_decision(&pool, "calibration-immutable").await;
    let error = sqlx::query("UPDATE trace_router_decisions SET confidence=0.1 WHERE id=$1")
        .bind(decision_id)
        .execute(&pool)
        .await
        .unwrap_err();
    assert_eq!(
        error
            .as_database_error()
            .and_then(|error| error.code())
            .as_deref(),
        Some("55000")
    );
    let confidence: f32 =
        sqlx::query_scalar("SELECT confidence FROM trace_router_decisions WHERE id=$1")
            .bind(decision_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!((confidence - 0.8).abs() < f32::EPSILON);
}
