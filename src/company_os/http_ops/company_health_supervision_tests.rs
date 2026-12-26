use super::super::http_companies::company_health;
use super::*;

#[tokio::test]
async fn company_health_exposes_worker_supervision_without_postgres() {
    let home = tempfile::tempdir().expect("health test home");
    let state = ConsoleState::new(home.path().to_path_buf(), None);
    let (status, Json(health)) = company_health(State(state)).await;
    // No ledger means the probe must fail, whatever the body says.
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(health["probe_ok"], false);
    assert_eq!(health["postgres_configured"], false);
    assert_eq!(
        health["worker_supervision"]["schema"],
        "hsm.worker_supervision.v3"
    );
    assert!(health["worker_supervision"]["observed_at"].is_string());
    assert!(health["worker_supervision"]["status"].is_string());
    assert!(health["worker_supervision"]["healthy"].is_boolean());
    assert_eq!(
        health["worker_supervision"]["policy"]["schema"],
        "hsm.worker_supervision.policy.v1"
    );
    assert!(health["worker_supervision"]["failing_workers"].is_array());
    assert!(health["worker_supervision"]["reasons"].is_array());
    assert!(health["worker_supervision"]["workers"].is_object());
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn company_audit_counts_only_that_companys_run_records(pool: PgPool) {
    let mut seeded = Vec::new();
    for slug in ["audit-scope-a", "audit-scope-b"] {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let task_id: Uuid = sqlx::query_scalar(
                "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Audit','in_progress',1) RETURNING id",
            )
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("seed task");
        seeded.push((company_id, task_id));
    }
    let (company_a, task_a) = seeded[0];
    let (company_b, task_b) = seeded[1];
    let mut tx = pool.begin().await.expect("begin");
    for (company_id, task_id, success) in [
        (company_a, task_a, true),
        (company_a, task_a, false),
        (company_b, task_b, true),
        (company_b, task_b, true),
        (company_b, task_b, false),
    ] {
        crate::company_os::execution_log::append_tx(
            &mut tx,
            task_id,
            company_id,
            "tool_complete",
            "worker-test",
            json!({ "tool_name": "read", "success": success }),
        )
        .await
        .expect("seed tool receipt");
    }
    tx.commit().await.expect("commit receipts");

    let audit = load_company_audit_summary(&pool, company_a).await;
    assert!(audit.available, "{}", audit.payload);
    assert_eq!(audit.payload["source"], "company_os");
    assert_eq!(
        audit.payload["tool_calls"], 2,
        "company B's receipts never count toward company A: {}",
        audit.payload
    );
    assert_eq!(audit.payload["failed_tool_calls"], 1, "{}", audit.payload);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn native_reclaimer_selects_only_expired_leased_native_runs(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('native-reclaimer-selection','Native reclaimer') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
    let expired_task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number,checked_out_by) VALUES($1,'Expired','in_progress',1,'original-worker') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed expired task");
    let live_task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number,checked_out_by) VALUES($1,'Live','in_progress',2,'live-worker') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed live task");
    for (task_id, session, lease_offset) in [
        (expired_task_id, "expired-session", "-1 second"),
        (live_task_id, "live-session", "5 minutes"),
    ] {
        let generation = Uuid::new_v4();
        sqlx::query(
            r#"INSERT INTO agent_runs(
                     company_id,task_id,external_system,status,meta,native_session_id,
                     worker_lease_generation,worker_lease_expires_at,worker_lease_heartbeat_at)
                   VALUES($1,$2,'hsm','running',jsonb_build_object('dispatch_generation',$3::text),
                          $4,$3,now()+$5::interval,now())"#,
        )
        .bind(company_id)
        .bind(task_id)
        .bind(generation)
        .bind(session)
        .bind(lease_offset)
        .execute(&pool)
        .await
        .expect("seed leased run");
    }

    let candidates = expired_native_worker_candidates(&pool, 8)
        .await
        .expect("scan expired native workers");
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].task_id, expired_task_id);
    assert_eq!(candidates[0].company_id, company_id);
    assert_eq!(candidates[0].actor, "original-worker");
}
