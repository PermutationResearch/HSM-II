use super::*;

async fn seed_company(pool: &sqlx::PgPool, slug: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company")
}

async fn seed_running_run(pool: &sqlx::PgPool, company_id: Uuid, external_run_id: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,external_run_id,external_system,status,meta) VALUES($1,$2,'zeron-desktop','running','{}') RETURNING id",
    )
    .bind(company_id)
    .bind(external_run_id)
    .fetch_one(pool)
    .await
    .expect("seed running run")
}

async fn settle(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    run_id: Uuid,
    status: &str,
    meta: Option<Value>,
    failure: Option<run_failure::ReportedFailure>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let (headers, admission) = seed_admission(pool, company_id, "desktop-host").await;
    patch_agent_run(
        State(ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-run-failure-tests"),
            Some(pool.clone()),
        )),
        Path((company_id, run_id)),
        headers,
        Extension(admission),
        Json(PatchRunBody {
            status: Some(status.into()),
            expected_status: None,
            summary: Some("desktop ACP session ended".into()),
            meta,
            finished_at: Some(true),
            failure,
        }),
    )
    .await
}

async fn run_meta(pool: &sqlx::PgPool, run_id: Uuid) -> Value {
    let meta: SqlxJson<Value> = sqlx::query_scalar("SELECT meta FROM agent_runs WHERE id=$1")
        .bind(run_id)
        .fetch_one(pool)
        .await
        .expect("read run meta");
    meta.0
}

/// `(summary, category, severity, occurrence_count)` for every papercut of the company.
async fn papercuts(pool: &sqlx::PgPool, company_id: Uuid) -> Vec<(String, String, String, i32)> {
    let mut tx = pool.begin().await.expect("begin");
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .expect("bind tenant");
    sqlx::query_as(
        "SELECT summary,category,severity,occurrence_count FROM company_papercuts WHERE company_id=$1 ORDER BY summary",
    )
    .bind(company_id)
    .fetch_all(&mut *tx)
    .await
    .expect("read papercuts")
}

/// `(run_id, authenticated_actor)` for every papercut occurrence of the company.
async fn occurrences(pool: &sqlx::PgPool, company_id: Uuid) -> Vec<(Option<Uuid>, String)> {
    let mut tx = pool.begin().await.expect("begin");
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .expect("bind tenant");
    sqlx::query_as(
        "SELECT run_id,authenticated_actor FROM company_papercut_occurrences WHERE company_id=$1 ORDER BY occurred_at,id",
    )
    .bind(company_id)
    .fetch_all(&mut *tx)
    .await
    .expect("read occurrences")
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn an_unexplained_error_is_recorded_and_repeats_aggregate_into_one_papercut(
    pool: sqlx::PgPool,
) {
    let company_id = seed_company(&pool, "run-failure-unreported").await;
    let first = seed_running_run(&pool, company_id, "acp-1").await;
    let second = seed_running_run(&pool, company_id, "acp-2").await;

    let settled = settle(&pool, company_id, first, "error", None, None)
        .await
        .expect("an error without a reason still settles");
    assert_eq!(
        settled.0["run"]["meta"]["failure"]["code"],
        "host_reason_unreported"
    );
    settle(&pool, company_id, second, "error", None, None)
        .await
        .expect("second error settles");

    let failure = &run_meta(&pool, second).await["failure"];
    assert_eq!(failure["code"], "host_reason_unreported");
    assert_eq!(failure["reported_by"], "server");
    assert_eq!(failure["schema"], "hsm.agent_run_failure.v1");
    assert_eq!(
        papercuts(&pool, company_id).await,
        vec![(
            "zeron-desktop run ended error: host_reason_unreported".to_string(),
            "broken-tool".to_string(),
            "medium".to_string(),
            2,
        )],
        "both silent errors land on one recurring papercut"
    );
    assert_eq!(
        occurrences(&pool, company_id).await,
        vec![
            (Some(first), "desktop-host".to_string()),
            (Some(second), "desktop-host".to_string()),
        ],
        "each occurrence links its run and the host that settled it"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn a_reported_reason_is_kept_and_cannot_be_forged_or_erased(pool: sqlx::PgPool) {
    let company_id = seed_company(&pool, "run-failure-reported").await;
    let run_id = seed_running_run(&pool, company_id, "acp-refusal").await;

    let refused = settle(
        &pool,
        company_id,
        run_id,
        "error",
        Some(json!({"failure": {"code": "forged", "reported_by": "server"}, "host_note": "kept"})),
        Some(run_failure::ReportedFailure {
            code: "ACP.stop_refusal".into(),
            detail: Some("model refused the turn".into()),
        }),
    )
    .await
    .expect("a reported failure settles");
    let failure = &refused.0["run"]["meta"]["failure"];
    assert_eq!(failure["code"], "acp.stop_refusal");
    assert_eq!(failure["detail"], "model refused the turn");
    assert_eq!(
        failure["reported_by"], "host",
        "a client meta.failure is stripped, not trusted"
    );
    assert_eq!(refused.0["run"]["meta"]["host_note"], "kept");

    settle(&pool, company_id, run_id, "error", None, None)
        .await
        .expect("an idempotent retry settles");
    assert_eq!(
        run_meta(&pool, run_id).await["failure"]["code"],
        "acp.stop_refusal",
        "a retry without a reason must not replace the reported one"
    );
    assert_eq!(
        papercuts(&pool, company_id).await,
        vec![(
            "zeron-desktop run ended error: acp.stop_refusal".to_string(),
            "broken-tool".to_string(),
            "medium".to_string(),
            1,
        )],
        "a retry is not a second occurrence"
    );

    let other = seed_running_run(&pool, company_id, "acp-bad-code").await;
    let refused = settle(
        &pool,
        company_id,
        other,
        "error",
        None,
        Some(run_failure::ReportedFailure {
            code: "not a code".into(),
            detail: None,
        }),
    )
    .await
    .expect_err("a malformed failure code is refused");
    assert_eq!(refused.0, StatusCode::BAD_REQUEST);
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT status FROM agent_runs WHERE id=$1")
            .bind(other)
            .fetch_one(&pool)
            .await
            .unwrap(),
        "running",
        "a refused settlement changes nothing"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn a_plain_cancel_is_not_a_failure(pool: sqlx::PgPool) {
    let company_id = seed_company(&pool, "run-failure-plain-cancel").await;
    let run_id = seed_running_run(&pool, company_id, "operator-stop").await;
    settle(&pool, company_id, run_id, "cancelled", None, None)
        .await
        .expect("cancel settles");
    assert!(run_meta(&pool, run_id).await.get("failure").is_none());
    assert!(papercuts(&pool, company_id).await.is_empty());
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn reconciled_orphans_record_their_failure_and_papercut(pool: sqlx::PgPool) {
    let company_id = seed_company(&pool, "run-failure-orphans").await;
    let desktop: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,external_run_id,external_system,status,meta) VALUES($1,'orphan-desktop','zeron-desktop','running','{\"execution_mode\":\"worker\"}') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
           VALUES($1,'test','run_capability_grant_issued','agent_run',$2,$3,'info','system')"#,
    )
    .bind(company_id)
    .bind(desktop.to_string())
    .bind(SqlxJson(
        json!({"grant_id": Uuid::new_v4(), "expires_at_unix": 1_i64}),
    ))
    .execute(&pool)
    .await
    .unwrap();
    let leaseless: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,external_run_id,external_system,status,started_at) VALUES($1,'orphan-worker','operator-chat','running',now()-interval '2 hours') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    assert_eq!(
        reconcile_expired_host_runs(&pool, 30 * 60, 20)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        reconcile_leaseless_running_runs(&pool, 3_600, 20)
            .await
            .unwrap(),
        1
    );

    let desktop_failure = &run_meta(&pool, desktop).await["failure"];
    assert_eq!(
        desktop_failure["code"],
        "desktop_terminal_settlement_missing"
    );
    assert_eq!(desktop_failure["reported_by"], "server");
    assert_eq!(
        desktop_failure["detail"],
        "orphaned_after_grant_expiry_grace"
    );
    let leaseless_meta = run_meta(&pool, leaseless).await;
    assert_eq!(
        leaseless_meta["failure"]["code"],
        "run_liveness_evidence_missing"
    );
    assert_eq!(
        leaseless_meta["reason"], "run_liveness_evidence_missing",
        "the existing reason field is kept"
    );

    assert_eq!(
        papercuts(&pool, company_id).await,
        vec![
            (
                "operator-chat run ended cancelled: run_liveness_evidence_missing".to_string(),
                "dead-end".to_string(),
                "low".to_string(),
                1,
            ),
            (
                "zeron-desktop run ended cancelled: desktop_terminal_settlement_missing"
                    .to_string(),
                "dead-end".to_string(),
                "low".to_string(),
                1,
            ),
        ]
    );
    let actors: Vec<String> = occurrences(&pool, company_id)
        .await
        .into_iter()
        .map(|(_, actor)| actor)
        .collect();
    assert_eq!(
        actors,
        vec!["desktop_run_reconciler", "liveness_reconciler"]
    );
}
