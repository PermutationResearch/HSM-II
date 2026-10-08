//! Public Pi admission races and human bot-configuration authority.
use super::pi_runtime::{pi_task, seed_model_policy_scope, PiTestEnvironment};
use super::*;

async fn observe_blocked_authority(
    pool: &PgPool,
    blocker: i32,
    exact_waiter: Option<i32>,
) -> Result<bool, sqlx::Error> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    while tokio::time::Instant::now() < deadline {
        let blocked: bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_stat_activity a WHERE a.datname=current_database() AND a.wait_event_type='Lock' AND a.query LIKE '%pg_advisory_xact_lock%' AND $1=ANY(pg_blocking_pids(a.pid)) AND ($2::integer IS NULL OR a.pid=$2))")
            .bind(blocker).bind(exact_waiter).fetch_one(pool).await?;
        if blocked {
            return Ok(true);
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    Ok(false)
}

#[sqlx::test(migrations = "./migrations")]
async fn pi_authority_revoked_after_http_admission_is_401_and_ledgered(pool: PgPool) {
    let _lock = ENV_LOCK.lock().await;
    let _transport = TransportEnvironment::new();
    let _pi = PiTestEnvironment::new();
    let f = Fixture::new(pool).await;
    let task = pi_task(&f).await;
    let mut first = Some(f.pool.begin().await.unwrap());
    let first_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut **first.as_mut().unwrap())
        .await
        .unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1::text,7046029254386353131))")
        .bind(f.company)
        .execute(&mut **first.as_mut().unwrap())
        .await
        .unwrap();
    let body = json!({"companyAgentId":f.agent,"taskId":task,"prompt":"Revoked authority must not execute","adapterConfig":{"runtime":"pi_durable","mode":"bridged","url":"http://127.0.0.1:9/wake","provider":"openrouter","model":"test-model","workspaceRoots":["/workspace"]}});
    let request = Request::builder()
        .method("POST")
        .uri(format!(
            "/api/company/companies/{}/external-adapter/wake",
            f.company
        ))
        .header("authorization", format!("Bearer {BEARER}"))
        .header("x-hsm-principal-token", &f.owner_token)
        .header("x-hsm-principal-company-id", f.company.to_string())
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let app = f.app.clone();
    let mut http = tokio::spawn(async move { app.oneshot(request).await });
    let mut queued = None;
    let mut gate = None;
    let control:Result<(),String>=async {
        if !observe_blocked_authority(&f.pool,first_pid,None).await.map_err(|e|e.to_string())? {
            return Err("initial HTTP admission never waited on owned authority lock A".into());
        }
        let pool=f.pool.clone();let company=f.company;
        let (sender,receiver)=tokio::sync::oneshot::channel();
        queued=Some(tokio::spawn(async move {
            let mut tx=pool.begin().await?;
            let pid:i32=sqlx::query_scalar("SELECT pg_backend_pid()").fetch_one(&mut *tx).await?;
            let _=sender.send(pid);
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1::text,7046029254386353131))")
                .bind(company).execute(&mut *tx).await?;
            Ok::<_,sqlx::Error>(tx)
        }));
        let gate_pid=tokio::time::timeout(std::time::Duration::from_secs(20),receiver).await
            .map_err(|e|e.to_string())?.map_err(|e|e.to_string())?;
        if !observe_blocked_authority(&f.pool,first_pid,Some(gate_pid)).await.map_err(|e|e.to_string())? {
            return Err("owned authority lock B never queued behind initial HTTP admission".into());
        }
        first.take().unwrap().commit().await.map_err(|e|e.to_string())?;
        gate=Some(queued.take().unwrap().await.map_err(|e|e.to_string())?.map_err(|e|e.to_string())?);
        if !observe_blocked_authority(&f.pool,gate_pid,None).await.map_err(|e|e.to_string())? {
            return Err("handler revalidation never waited on owned authority lock B".into());
        }
        // A controlled authority change in the same canonical company lock:
        // middleware admitted the request, but the handler must revalidate it.
        let revoked = sqlx::query("UPDATE company_principal_tokens SET status='revoked',revoked_at=clock_timestamp() WHERE company_id=$1 AND token_hash=$2")
            .bind(f.company).bind(hash_principal_token(&f.owner_token))
            .execute(&mut **gate.as_mut().unwrap()).await.map_err(|e|e.to_string())?;
        if revoked.rows_affected()!=1 {return Err("authority fixture did not revoke exactly one token".into());}
        let revoked_status: String=sqlx::query_scalar("SELECT status FROM company_principal_tokens WHERE company_id=$1 AND token_hash=$2")
            .bind(f.company).bind(hash_principal_token(&f.owner_token)).fetch_one(&mut **gate.as_mut().unwrap()).await.map_err(|e|e.to_string())?;
        if revoked_status!="revoked" {return Err("canonical token revocation was not persisted".into());}
        gate.take().unwrap().commit().await.map_err(|e|e.to_string())?;
        Ok(())
    }.await;
    // Every failure path releases both locks and joins all spawned work before
    // asserting; a failed barrier cannot leave a test request or transaction.
    if let Some(tx) = first.take() {
        let _ = tx.rollback().await;
    }
    if let Some(tx) = gate.take() {
        let _ = tx.rollback().await;
    }
    if let Some(handle) = queued.take() {
        if let Ok(Ok(tx)) = handle.await {
            let _ = tx.rollback().await;
        }
    }
    let response = match tokio::time::timeout(std::time::Duration::from_secs(60), &mut http).await {
        Ok(value) => Some(value),
        Err(_) => {
            http.abort();
            let _ = http.await;
            None
        }
    };
    assert!(control.is_ok(), "authority race setup: {control:?}");
    let response = response
        .expect("owned HTTP request timed out")
        .unwrap()
        .unwrap();
    let status = response.status();
    let value: Value = serde_json::from_slice(
        &axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "post-admission revocation lost its actual authority status: {value}"
    );
    let receipts:i64=sqlx::query_scalar("SELECT count(*) FROM task_events WHERE company_id=$1 AND task_id=$2 AND event_type='dispatch_refused' AND payload->>'runtime'='pi_durable' AND payload->>'http_status'='401'")
        .bind(f.company).bind(task).fetch_one(&f.pool).await.unwrap();
    assert_eq!(
        receipts, 1,
        "post-admission authority refusal must be ledgered once"
    );
    let runs: i64 =
        sqlx::query_scalar("SELECT count(*) FROM agent_runs WHERE company_id=$1 AND task_id=$2")
            .bind(f.company)
            .bind(task)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert_eq!(runs, 0, "revoked authority must not admit a bot run");
}

async fn has_refusal_receipt(f: &Fixture, response: &Value) -> bool {
    let reason = response
        .get("reason_code")
        .or_else(|| response.get("code"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let receipts:i64=sqlx::query_scalar("SELECT count(*) FROM governance_events WHERE company_id=$1 AND action IN ('company_mutation_refused','company_agent_update_refused') AND (payload->>'reason_code'=$2 OR payload->>'reason'=$2)")
        .bind(f.company).bind(reason).fetch_one(&f.pool).await.unwrap();
    !reason.is_empty() && receipts > 0
}

#[sqlx::test(migrations = "./migrations")]
async fn human_owner_configures_pi_bot_but_admin_member_and_model_do_not(pool: PgPool) {
    let _lock = ENV_LOCK.lock().await;
    let _transport = TransportEnvironment::new();
    let _pi = PiTestEnvironment::new();
    let f = Fixture::new(pool).await;
    let _task = pi_task(&f).await;
    seed_model_policy_scope(&f).await;
    let original_config: Option<sqlx::types::Json<Value>> = sqlx::query_scalar(
        "SELECT adapter_config FROM company_agents WHERE company_id=$1 AND id=$2",
    )
    .bind(f.company)
    .bind(f.agent)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    let path = format!("/api/company/companies/{}/agents/{}", f.company, f.agent);
    let config = json!({"runtime":"pi_durable","mode":"bridged","url":"https://pi.example/wake","provider":"openrouter","model":"test-model","workspaceRoots":["/workspace"]});
    let patch = json!({"adapter_type":"external","adapter_config":config});
    let member = seed_human(&f.pool, f.company, "bot-config-member", "member").await;
    for token in [&f.caller_token, &member] {
        let (status, denied) = f.request_method("PATCH", token, &path, patch.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
        assert!(
            has_refusal_receipt(&f, &denied).await,
            "configuration denial missing governed receipt: {denied}"
        );
    }
    sqlx::query("UPDATE company_agents SET role='owner' WHERE company_id=$1 AND id=$2")
        .bind(f.company)
        .bind(f.agent)
        .execute(&f.pool)
        .await
        .unwrap();
    let (status, denied) = f
        .request_method("PATCH", &f.agent_token, &path, patch.clone())
        .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "model owner label acquired configuration authority: {denied}"
    );
    assert!(
        has_refusal_receipt(&f, &denied).await,
        "model configuration denial missing governed receipt: {denied}"
    );
    sqlx::query("UPDATE company_agents SET role='worker' WHERE company_id=$1 AND id=$2")
        .bind(f.company)
        .bind(f.agent)
        .execute(&f.pool)
        .await
        .unwrap();
    let list_path = format!("/api/company/companies/{}/agents", f.company);
    let (member_status, member_roster) = f
        .request_method("GET", &member, &list_path, Value::Null)
        .await;
    assert_eq!(
        member_status,
        StatusCode::FORBIDDEN,
        "member accessed operator roster: {member_roster}"
    );
    let other_company: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES($1,'Other company') RETURNING id",
    )
    .bind(format!("pi-roster-other-{}", Uuid::new_v4()))
    .fetch_one(&f.pool)
    .await
    .unwrap();
    let (foreign_status, foreign_roster) = f
        .request_method(
            "GET",
            &f.owner_token,
            &format!("/api/company/companies/{other_company}/agents"),
            Value::Null,
        )
        .await;
    assert!(
        foreign_status.is_client_error(),
        "own-company token accessed foreign operator roster: {foreign_roster}"
    );
    assert!(
        foreign_roster.get("agents").is_none(),
        "foreign company roster was disclosed"
    );
    let (admin_status, admin_roster) = f
        .request_method("GET", &f.caller_token, &list_path, Value::Null)
        .await;
    assert_eq!(
        admin_status,
        StatusCode::OK,
        "authorized admin cannot inspect operator roster: {admin_roster}"
    );
    let (status, roster) = f
        .request_method("GET", &f.owner_token, &list_path, Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK, "{roster}");
    let bot = roster["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|agent| agent["id"] == json!(f.agent))
        .unwrap();
    assert!(
        bot.get("adapter_config").is_none(),
        "operator roster must not disclose private runtime configuration"
    );
    let before: Option<sqlx::types::Json<Value>> = sqlx::query_scalar(
        "SELECT adapter_config FROM company_agents WHERE company_id=$1 AND id=$2",
    )
    .bind(f.company)
    .bind(f.agent)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(
        before, original_config,
        "refused callers changed persisted runtime configuration"
    );
    let (status, configured) = f
        .request_method("PATCH", &f.owner_token, &path, patch)
        .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "human owner could not configure the bot: {configured}"
    );
    let (status, roster) = f
        .request_method("GET", &f.owner_token, &list_path, Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK, "{roster}");
    let bot = roster["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|agent| agent["id"] == json!(f.agent))
        .unwrap();
    assert_eq!(bot["adapter_type"], "external");
    assert!(
        bot.get("adapter_config").is_none(),
        "operator roster disclosed private runtime configuration"
    );
    let persisted: sqlx::types::Json<Value> = sqlx::query_scalar(
        "SELECT adapter_config FROM company_agents WHERE company_id=$1 AND id=$2",
    )
    .bind(f.company)
    .bind(f.agent)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(
        persisted.0, config,
        "authorized configuration must persist on the stable company-agent identity"
    );
}
