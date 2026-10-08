//! Public Pi runtime identity, dispatch and result recovery sequences.
use super::*;

// Initial scoped authority lets model-negative scenarios reach the human
// configuration/oversight gates rather than fail the unrelated delegation gate.
pub(super) async fn seed_model_policy_scope(f: &Fixture) {
    let issuer: Uuid = sqlx::query_scalar("INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'policy-fixture-issuer','owner','active') RETURNING id")
        .bind(f.company).fetch_one(&f.pool).await.unwrap();
    sqlx::query("UPDATE company_delegations SET status='revoked' WHERE company_id=$1 AND grantee_id=$2 AND action_scope='company_os:policy' AND status='active'")
        .bind(f.company).bind(f.agent).execute(&f.pool).await.unwrap();
    sqlx::query("INSERT INTO company_delegations(company_id,grantor,grantee,action_scope,expires_at,metadata,grantor_kind,grantor_id,grantee_kind,grantee_id) VALUES($1,'policy-fixture-issuer','owner','company_os:policy',clock_timestamp()+interval '1 hour','{}','company_agent',$2,'company_agent',$3)")
        .bind(f.company).bind(issuer).bind(f.agent).execute(&f.pool).await.unwrap();
}

#[sqlx::test(migrations = "./migrations")]
async fn pi_identity_requires_live_signed_run_and_matching_agent_token(pool: PgPool) {
    let _lock = ENV_LOCK.lock().await;
    let _environment = TransportEnvironment::new();
    let _pi_environment = PiTestEnvironment::new();
    let f = Fixture::new(pool).await;
    seed_model_policy_scope(&f).await;
    // A real model principal is necessary to exercise oversight, rather than
    // the bootstrap human owner row that the fixture initially provisions.
    sqlx::query("UPDATE company_agents SET role='worker',adapter_type='external' WHERE company_id=$1 AND id=$2")
        .bind(f.company).bind(f.agent).execute(&f.pool).await.unwrap();
    let task: Uuid = sqlx::query_scalar("INSERT INTO tasks(company_id,title,state,display_number,owner_persona) VALUES($1,'Pi bot task','open',1,$2) RETURNING id")
        .bind(f.company).bind(f.agent.to_string()).fetch_one(&f.pool).await.unwrap();
    let run = Uuid::new_v4();
    sqlx::query("INSERT INTO agent_runs(id,company_id,company_agent_id,task_id,status,external_system,meta) VALUES($1,$2,$3,$4,'running','external_adapter',$5)")
        .bind(run).bind(f.company).bind(f.agent).bind(task).bind(json!({"provider":"anthropic","model":"claude-test"})).execute(&f.pool).await.unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let signed = company_os_run_capability::issue(
        &[1u8; 32],
        company_os_run_capability::GrantRequest {
            company_id: f.company,
            run_id: run,
            task_id: Some(task),
            principal: "owner".into(),
            role: "worker".into(),
            provider: "anthropic".into(),
            model: "claude-test".into(),
            workspace_roots: vec!["/world".into()],
            policy_version: None,
            guardrail_contract_digest: None,
            allow_subagents: false,
            budget_monthly_cents: None,
            issued_at_unix: now,
            expires_at_unix: now + 3600,
        },
    )
    .unwrap();
    sqlx::query("INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,severity,origin) VALUES($1,'owner','run_capability_grant_issued','agent_run',$2,$3,'info','system')")
        .bind(f.company).bind(run.to_string()).bind(serde_json::to_value(&signed.claims).unwrap()).execute(&f.pool).await.unwrap();
    let path = format!(
        "/api/company/companies/{}/agent-runs/{run}/capability-actions/identity",
        f.company
    );
    let request = |token: &str, suffix: &str| {
        Request::builder()
            .method("GET")
            .uri(format!("{path}{suffix}"))
            .header("authorization", format!("Bearer {BEARER}"))
            .header("x-hsm-principal-token", token)
            .header("x-hsm-principal-company-id", f.company.to_string())
            .header("x-hsm-run-capability-grant", &signed.payload)
            .header("x-hsm-run-capability-signature", &signed.signature)
            .body(Body::empty())
            .unwrap()
    };
    let response = f
        .app
        .clone()
        .oneshot(request(&f.agent_token, ""))
        .await
        .unwrap();
    let status = response.status();
    let value: Value = serde_json::from_slice(
        &axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(status, StatusCode::OK, "{value}");
    assert_eq!(value["verified"], true);
    assert_eq!(value["company_agent_id"], json!(f.agent));
    assert_eq!(value["task_id"], json!(task));
    assert!(!value.to_string().contains(&signed.payload));
    let response = f
        .app
        .clone()
        .oneshot(request(&f.owner_token, ""))
        .await
        .unwrap();
    assert!(
        matches!(
            response.status(),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
        ),
        "human credentials must not authenticate bot wake: {}",
        response.status()
    );

    let suspension_path = format!(
        "/api/company/companies/{}/agents/{}/suspension",
        f.company, f.agent
    );
    let member_token = seed_human(&f.pool, f.company, "ordinary-member", "member").await;
    let (status, denied) = f
        .request_path(
            &member_token,
            &suspension_path,
            json!({"reason":"Member attempted owner oversight."}),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
    let denied_reason = denied
        .get("reason_code")
        .or_else(|| denied.get("code"))
        .and_then(Value::as_str)
        .unwrap();
    let denial_receipts: i64=sqlx::query_scalar("SELECT count(*) FROM governance_events WHERE company_id=$1 AND action IN ('company_mutation_refused','company_agent_update_refused') AND (payload->>'reason_code'=$2 OR payload->>'reason'=$2)")
        .bind(f.company).bind(denied_reason).fetch_one(&f.pool).await.unwrap();
    assert!(
        denial_receipts > 0,
        "owner oversight refusal must be ledgered"
    );
    let (status, flagged) = f
        .request_path(
            &f.owner_token,
            &suspension_path,
            json!({"reason":"Operator paused this bot for review."}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{flagged}");
    assert!(
        flagged["cancelled_run_ids"]
            .as_array()
            .unwrap()
            .contains(&json!(run)),
        "oversight must stop its in-flight run"
    );
    // Isolate oversight from the independently verified cancellation guard.
    sqlx::query("UPDATE agent_runs SET cancel_requested_at=NULL,cancel_requested_by=NULL WHERE company_id=$1 AND id=$2")
        .bind(f.company).bind(run).execute(&f.pool).await.unwrap();
    let response = f
        .app
        .clone()
        .oneshot(request(&f.agent_token, ""))
        .await
        .unwrap();
    let suspended_execution_status = response.status();
    let response = f
        .app
        .clone()
        .oneshot(request(&f.agent_token, "?purpose=result"))
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "paused agents must still retrieve already committed results"
    );
    // Even an owner label never gives a model principal human oversight authority.
    sqlx::query("UPDATE company_agents SET role='owner' WHERE company_id=$1 AND id=$2")
        .bind(f.company)
        .bind(f.agent)
        .execute(&f.pool)
        .await
        .unwrap();
    let (status, denied) = f
        .request_path(
            &f.agent_token,
            &format!("{suspension_path}/lift"),
            json!({"reason":"Model attempted to lift its own suspension."}),
        )
        .await;
    assert_eq!(status, StatusCode::LOCKED, "{denied}");
    let model_denied_reason = denied["reason_code"].as_str().unwrap();
    let model_denied_code = denied["code"].as_str().unwrap();
    let model_denial_receipts: i64=sqlx::query_scalar("SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='company_mutation_refused' AND payload->>'reason'=$2 AND payload#>>'{detail,reason_code}'=$3")
        .bind(f.company).bind(model_denied_code).bind(model_denied_reason).fetch_one(&f.pool).await.unwrap();
    assert!(
        model_denial_receipts > 0,
        "suspended model oversight refusal must append its own receipt"
    );

    sqlx::query("UPDATE company_agents SET role='worker' WHERE company_id=$1 AND id=$2")
        .bind(f.company)
        .bind(f.agent)
        .execute(&f.pool)
        .await
        .unwrap();
    let (status, lifted) = f
        .request_path(
            &f.owner_token,
            &format!("{suspension_path}/lift"),
            json!({"reason":"Operator review completed."}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{lifted}");

    // Seed the asynchronous cancellation state, keeping the run active so
    // result-only identity proves polling can drain already completed work.
    sqlx::query("UPDATE agent_runs SET cancel_requested_at=clock_timestamp(),cancel_requested_by='test-owner' WHERE company_id=$1 AND id=$2")
        .bind(f.company).bind(run).execute(&f.pool).await.unwrap();
    let response = f
        .app
        .clone()
        .oneshot(request(&f.agent_token, ""))
        .await
        .unwrap();
    let cancelled_execution_status = response.status();
    assert_eq!(
        (suspended_execution_status, cancelled_execution_status),
        (StatusCode::LOCKED, StatusCode::CONFLICT),
        "oversight and cancellation must both stop new inference"
    );
    let response = f
        .app
        .clone()
        .oneshot(request(&f.agent_token, "?purpose=result"))
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "cancelled work can still retrieve its committed result"
    );
    sqlx::query("UPDATE company_principal_tokens SET status='revoked',revoked_at=clock_timestamp() WHERE company_id=$1 AND token_hash=$2")
        .bind(f.company).bind(hash_principal_token(&f.agent_token)).execute(&f.pool).await.unwrap();
    for suffix in ["", "?purpose=result"] {
        let response = f
            .app
            .clone()
            .oneshot(request(&f.agent_token, suffix))
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "a revoked token has no execution or result access"
        );
    }
}

pub(super) struct PiTestEnvironment(Vec<(&'static str, Option<String>)>);
impl PiTestEnvironment {
    pub(super) fn new() -> Self {
        let values = [
            ("HSM_ALLOW_PRIVATE_EGRESS", "1"),
            (
                "HSM_RUN_CAPABILITY_SIGNING_KEY",
                "base64:AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=",
            ),
        ];
        let previous = values
            .iter()
            .map(|(key, _)| (*key, std::env::var(key).ok()))
            .collect();
        for (key, value) in values {
            std::env::set_var(key, value);
        }
        Self(previous)
    }
}
impl Drop for PiTestEnvironment {
    fn drop(&mut self) {
        for (key, previous) in &self.0 {
            match previous {
                Some(value) => std::env::set_var(key, value),
                None => std::env::remove_var(key),
            }
        }
    }
}

pub(super) async fn pi_task(f: &Fixture) -> Uuid {
    sqlx::query("UPDATE company_agents SET role='worker',adapter_type='external' WHERE company_id=$1 AND id=$2")
        .bind(f.company).bind(f.agent).execute(&f.pool).await.unwrap();
    // This is initial company capacity setup, not a bypass of run admission.
    sqlx::query("INSERT INTO company_autonomy_policies(company_id,autonomy_enabled,kill_switch,max_concurrent_runs,daily_budget_usd,updated_by) VALUES($1,true,false,4,1000,'test-owner') ON CONFLICT(company_id) DO NOTHING")
        .bind(f.company).execute(&f.pool).await.unwrap();
    sqlx::query_scalar("INSERT INTO tasks(company_id,title,state,display_number,owner_persona) VALUES($1,'Pi bot turn','open',1,$2) RETURNING id")
        .bind(f.company).bind(f.agent.to_string()).fetch_one(&f.pool).await.unwrap()
}

fn pi_wake(
    task: Uuid,
    agent: Uuid,
    config: Value,
) -> hyper_stigmergy::company_os::external_adapter::ExternalWakeBody {
    serde_json::from_value(json!({"taskId":task,"companyAgentId":agent,"prompt":"Explain this task","adapterConfig":config})).unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn pi_runtime_refuses_noop_without_admitting_a_run(pool: PgPool) {
    let _lock = ENV_LOCK.lock().await;
    let _transport = TransportEnvironment::new();
    let _pi = PiTestEnvironment::new();
    let f = Fixture::new(pool).await;
    let task = pi_task(&f).await;
    let result = hyper_stigmergy::company_os::external_adapter::dispatch_external_wake(&f.pool, f.company,
        pi_wake(task,f.agent,json!({"runtime":"pi_durable","mode":"noop","provider":"openrouter","model":"test-model","workspaceRoots":["/workspace"]}))).await;
    assert!(
        result.is_err(),
        "a configured Pi bot must execute through its bridged lane"
    );
    let runs: i64 =
        sqlx::query_scalar("SELECT count(*) FROM agent_runs WHERE company_id=$1 AND task_id=$2")
            .bind(f.company)
            .bind(task)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert_eq!(
        runs, 0,
        "refused runtime configuration must roll back admission"
    );
    let receipts: i64=sqlx::query_scalar("SELECT count(*) FROM task_events WHERE company_id=$1 AND task_id=$2 AND event_type='dispatch_refused' AND payload->>'runtime'='pi_durable' AND payload->>'reason' IN ('pi_durable_configuration_invalid','pi_durable_admission_refused')")
        .bind(f.company).bind(task).fetch_one(&f.pool).await.unwrap();
    assert_eq!(
        receipts, 1,
        "refused Pi admission must append an observable task receipt"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn pi_runtime_rejects_a_foreign_agent_without_admission(pool: PgPool) {
    let _lock = ENV_LOCK.lock().await;
    let _transport = TransportEnvironment::new();
    let _pi = PiTestEnvironment::new();
    let f = Fixture::new(pool).await;
    let task = pi_task(&f).await;
    let other:Uuid=sqlx::query_scalar("INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'other-pi-agent','worker','active') RETURNING id").bind(f.company).fetch_one(&f.pool).await.unwrap();
    let result = hyper_stigmergy::company_os::external_adapter::dispatch_external_wake(&f.pool,f.company,
        pi_wake(task,other,json!({"runtime":"pi_durable","mode":"bridged","url":"http://127.0.0.1:9/wake","provider":"openrouter","model":"test-model","workspaceRoots":["/workspace"]}))).await;
    assert!(
        result.is_err(),
        "runtime agent identity must match the stored task assignment"
    );
    let runs: i64 =
        sqlx::query_scalar("SELECT count(*) FROM agent_runs WHERE company_id=$1 AND task_id=$2")
            .bind(f.company)
            .bind(task)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert_eq!(runs, 0);
    let receipts: i64=sqlx::query_scalar("SELECT count(*) FROM task_events WHERE company_id=$1 AND task_id=$2 AND event_type='dispatch_refused' AND payload->>'runtime'='pi_durable' AND payload->>'reason' IN ('pi_durable_configuration_invalid','pi_durable_admission_refused')")
        .bind(f.company).bind(task).fetch_one(&f.pool).await.unwrap();
    assert_eq!(
        receipts, 1,
        "refused Pi admission must append an observable task receipt"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn pi_runtime_delivers_a_signed_run_and_reconciles_its_answer(pool: PgPool) {
    use axum::{
        extract::Path,
        routing::{get, post},
        Json,
    };
    let _lock = ENV_LOCK.lock().await;
    let _transport = TransportEnvironment::new();
    let _pi = PiTestEnvironment::new();
    let f = Fixture::new(pool).await;
    let task = pi_task(&f).await;
    let captured = std::sync::Arc::new(tokio::sync::Mutex::new(None::<Value>));
    let sink = captured.clone();
    let deliveries = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let wake_count = deliveries.clone();
    let status_count = deliveries.clone();
    let mock = Router::new().route("/wake",post(move |Json(value):Json<Value>| {
        let sink=sink.clone(); let wake_count=wake_count.clone(); async move {
            wake_count.fetch_add(1,std::sync::atomic::Ordering::SeqCst);
            let request=value["run_id"].clone();
            let echo=value["instructions_bundle"]["run_binding"].clone();
            *sink.lock().await=Some(value);
            Json(json!({"status":"running","requestId":request,"run_binding":echo}))
        }
    })).route("/bots/:company/:agent/run-status/:run",get(move |Path((_company,_agent,run)):Path<(String,String,String)>| {
        let count=status_count.clone(); async move {
            if count.load(std::sync::atomic::Ordering::SeqCst)<2 {
                (StatusCode::NOT_FOUND,Json(json!({"error":"submission not found"})))
            } else {
                (StatusCode::OK,Json(json!({"status":"answered","requestId":run,"answer":"The bot completed the task."})))
            }
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        axum::serve(listener, mock)
            .with_graceful_shutdown(async {
                let _ = stopped.await;
            })
            .await
            .unwrap();
    });
    let mut wake = pi_wake(
        task,
        f.agent,
        json!({"runtime":"pi_durable","mode":"bridged","url":format!("http://{address}/wake"),"provider":"openrouter","model":"test-model","workspaceRoots":["/workspace"]}),
    );
    wake.instructions_bundle = Some(json!({"approval_continuation":true}));
    let result = hyper_stigmergy::company_os::external_adapter::dispatch_external_wake(
        &f.pool, f.company, wake,
    )
    .await;
    // Always join the fixture server, including when admission fails.
    if let Err(error) = &result {
        let _ = stop.send(());
        server.await.unwrap();
        panic!("Pi admission failed: {error:?}");
    }
    let admitted = result.unwrap();
    let run = Uuid::parse_str(admitted["run"]["id"].as_str().unwrap()).unwrap();
    let sent = captured.lock().await.clone().unwrap_or(Value::Null);
    let binding = &sent["instructions_bundle"]["run_binding"];
    let validation_status = if let (Some(payload), Some(signature)) =
        (binding["payload"].as_str(), binding["signature"].as_str())
    {
        f.app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!(
                        "/api/company/companies/{}/agent-runs/{run}/capability-actions/identity",
                        f.company
                    ))
                    .header("authorization", format!("Bearer {BEARER}"))
                    .header("x-hsm-principal-token", &f.agent_token)
                    .header("x-hsm-run-capability-grant", payload)
                    .header("x-hsm-run-capability-signature", signature)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
            .status()
    } else {
        StatusCode::BAD_REQUEST
    };
    let recovery =
        hyper_stigmergy::company_os::external_adapter::reconcile_bridged_runs(&f.pool, f.company)
            .await;
    let reconciliation =
        hyper_stigmergy::company_os::external_adapter::reconcile_bridged_runs(&f.pool, f.company)
            .await;
    let _ = stop.send(());
    server.await.unwrap();
    assert_eq!(sent["company_id"], json!(f.company));
    assert_eq!(sent["company_agent_id"], json!(f.agent));
    assert_eq!(sent["task_id"], json!(task));
    assert_eq!(binding["run_id"], json!(run));
    let exposed = admitted["delivery"].to_string();
    for field in ["payload", "signature"] {
        assert!(
            !exposed.contains(binding[field].as_str().expect("signed transport field")),
            "echoed authority must not enter desktop projections"
        );
    }

    assert_eq!(
        validation_status,
        StatusCode::OK,
        "transport must validate the actual server-issued grant"
    );
    recovery.expect("missing Worker submission redelivery");
    assert_eq!(
        deliveries.load(std::sync::atomic::Ordering::SeqCst),
        2,
        "recovery must deliver the same admitted run once more"
    );
    assert_eq!(
        sent["approval_continuation"], false,
        "caller cannot forge an approved continuation on initial wake"
    );
    reconciliation.expect("durable result reconciliation");
    let completed: (String, Option<String>) =
        sqlx::query_as("SELECT status,summary FROM agent_runs WHERE company_id=$1 AND id=$2")
            .bind(f.company)
            .bind(run)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert_eq!(
        completed,
        ("success".into(), Some("The bot completed the task.".into()))
    );
    let state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE company_id=$1 AND id=$2")
        .bind(f.company)
        .bind(task)
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert_eq!(
        state, "done",
        "the same authoritative completion must settle the assigned task"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn read_only_expressions_cannot_write_or_consume_named_approval(pool: PgPool) {
    let _lock = ENV_LOCK.lock().await;
    let _environment = TransportEnvironment::new();
    let f = Fixture::new(pool).await;
    let call = json!({"name":"put!","args":["safe/expression",1]});
    let (status, pending) = f.request(&f.caller_token, "calls", call.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{pending}");
    let request_id = Uuid::parse_str(pending["approval_request_id"].as_str().unwrap()).unwrap();
    let key: String =
        sqlx::query_scalar("SELECT subject_id FROM company_approval_requests WHERE id=$1")
            .bind(request_id)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    let (status, decision) = f
        .request_path(
            &f.owner_token,
            &format!(
                "/api/company/companies/{}/tool-call-approvals/decision",
                f.company
            ),
            json!({"approval_key":key,"decision":"approve"}),
        )
        .await;
    assert!(status.is_success(), "{status}: {decision}");
    for expression in [
        "(put! \"safe/expression\" 1)",
        "(do (+ 1 1) (put! \"safe/expression\" 1))",
    ] {
        let (status, value) = f
            .request(&f.caller_token, "calls", json!({"expression":expression}))
            .await;
        assert_eq!(status, StatusCode::OK, "{value}");
        assert_eq!(
            value["outcome"]["ok"], false,
            "expression escaped its read-only contract: {value}"
        );
        assert_eq!(value["outcome"]["error"]["kind"], "effect", "{value}");
        assert!(
            value.get("approval_request_id").is_none(),
            "read-only expressions must not ask for write authority"
        );
    }
    assert_eq!(f.value("safe/expression").await, None);
    let approval_status: String =
        sqlx::query_scalar("SELECT status FROM company_approval_requests WHERE id=$1")
            .bind(request_id)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert_eq!(
        approval_status, "approved",
        "read-only expression attempts consumed named-call authority"
    );
    f.ok(&f.caller_token, "calls", call).await;
    assert_eq!(f.value("safe/expression").await, Some(json!(1)));
}

#[sqlx::test(migrations = "./migrations")]
async fn pi_approval_wait_preserves_run_and_resumes_only_after_exact_decision(pool: PgPool) {
    use axum::{
        extract::Path,
        routing::{get, post},
        Json,
    };
    let _lock = ENV_LOCK.lock().await;
    let _transport = TransportEnvironment::new();
    let _pi = PiTestEnvironment::new();
    let f = Fixture::new(pool).await;
    let task = pi_task(&f).await;
    let request_id = Uuid::new_v4();
    let native_id = Uuid::new_v4();
    let wakes = std::sync::Arc::new(tokio::sync::Mutex::new(Vec::<Value>::new()));
    let captured = wakes.clone();
    let status_wakes = wakes.clone();
    let polls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = polls.clone();
    let mock=Router::new().route("/wake",post(move |Json(value):Json<Value>| {
        let captured=captured.clone();async move{
            let id=value["run_id"].clone(); captured.lock().await.push(value);
            Json(json!({"status":"running","requestId":id}))
        }
    })).route("/bots/:company/:agent/run-status/:run",get(move |Path((_,_,run)):Path<(String,String,String)>|{
        let wakes=status_wakes.clone();let counted=counted.clone();async move{
            counted.fetch_add(1,std::sync::atomic::Ordering::SeqCst);
            if wakes.lock().await.len()>1 {Json(json!({"status":"answered","requestId":run,"answer":"Approved task completed."}))}
            else {Json(json!({"status":"waiting_for_approval","requestId":run,"approval_request_ids":[request_id,native_id]}))}
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        axum::serve(listener, mock)
            .with_graceful_shutdown(async {
                let _ = stopped.await;
            })
            .await
            .unwrap()
    });
    let mut wake = pi_wake(
        task,
        f.agent,
        json!({"runtime":"pi_durable","mode":"bridged","url":format!("http://{address}/wake"),"provider":"openrouter","model":"test-model","workspaceRoots":["/workspace"]}),
    );
    wake.actor = Some("human-owner".into());
    let result = hyper_stigmergy::company_os::external_adapter::dispatch_external_wake(
        &f.pool, f.company, wake,
    )
    .await;
    if result.is_err() {
        let _ = stop.send(());
        server.await.unwrap();
        panic!("admission: {result:?}");
    }
    let admitted = result.unwrap();
    let run = Uuid::parse_str(admitted["run"]["id"].as_str().unwrap()).unwrap();
    let approval_key = format!("approval:v1:{}", Uuid::new_v4().simple());
    sqlx::query("INSERT INTO company_approval_requests(id,company_id,risk_domain,risk_level,action_type,subject_type,subject_id,request_payload,policy_reason,status,requested_by,expires_at) VALUES($1,$2,'agent_tool_calls','high','tool_call','tool_call',$3,$4,'tool policy requires human approval','pending','owner',clock_timestamp()+interval '24 hours')")
        .bind(request_id).bind(f.company).bind(&approval_key).bind(json!({"schema":"hsm.company_os.tool_call_approval_request.v1","approval_key":approval_key,"tool_name":"company_world_call","run_id":run,"task_id":task,"effect_class":"internal_mutation","summary":"fixture exact approved write"})).execute(&f.pool).await.unwrap();
    let native_digest = "a".repeat(64);
    sqlx::query("INSERT INTO company_approval_requests(id,company_id,risk_domain,risk_level,action_type,subject_type,subject_id,request_payload,policy_reason,status,requested_by,expires_at) VALUES($1,$2,'agent_native_actions','high','native_action','run_capability_action',$3,$4,'fixture native world tool requires human approval','pending','owner',clock_timestamp()+interval '24 hours')")
        .bind(native_id).bind(f.company).bind(&native_digest).bind(json!({"schema":"hsm.company_os.native_action_approval_request.v1","company_id":f.company,"principal":"owner","run_id":run,"task_id":task,"semantic_digest":native_digest,"tool_name":"company_world_call","effect_class":"internal_mutation","tool_params":{"private_history":"approval-private-sentinel"}})).execute(&f.pool).await.unwrap();
    let (inbox_status, inbox) = f
        .request_method(
            "GET",
            &f.owner_token,
            &format!("/api/company/companies/{}/world/approvals", f.company),
            Value::Null,
        )
        .await;
    let native_projection = inbox["requests"]
        .as_array()
        .and_then(|entries| entries.iter().find(|entry| entry["id"] == json!(native_id)))
        .cloned()
        .unwrap_or(Value::Null);
    let first =
        hyper_stigmergy::company_os::external_adapter::reconcile_bridged_runs(&f.pool, f.company)
            .await;
    let (patch_status, patch_body) = f.request_method("PATCH", &f.owner_token,
        &format!("/api/company/companies/{}/agent-runs/{run}", f.company),
        json!({"meta":{"pi_approval_pause":{"ids":[Uuid::new_v4()],"deadline_ms":0,"actor":"human-owner"},"pi_paused_ms":86_400_000,"execution_mode":"noop","external_adapter":{"adapter_config":{"runtime":"noop","mode":"noop","provider":"forged","model":"forged","workspaceRoots":["/forged"],"url":"http://127.0.0.1:9/wake"},"wake_plan":{"mode":"noop","bridged_max_ms":1}}}})).await;
    let (get_status, protected) = f
        .request_method(
            "GET",
            &f.owner_token,
            &format!("/api/company/companies/{}/agent-runs/{run}", f.company),
            Value::Null,
        )
        .await;
    if get_status != StatusCode::OK
        || protected["run"]["meta"]["execution_mode"] != "external_adapter"
        || protected["run"]["meta"]["external_adapter"]["adapter_config"]["runtime"] != "pi_durable"
        || protected["run"]["meta"]["pi_approval_pause"]["ids"] != json!([request_id, native_id])
        || protected["run"]["meta"]["pi_paused_ms"]
            .as_i64()
            .unwrap_or(0)
            != 0
    {
        let _ = stop.send(());
        server.await.unwrap();
        panic!("public PATCH rewrote admitted runtime or server-owned approval accounting: {get_status}: {protected}");
    }
    // Simulate twenty minutes of human waiting; inference time is unchanged.
    sqlx::query("UPDATE agent_runs SET started_at=started_at-interval '20 minutes',meta=jsonb_set(meta,'{pi_approval_pause,started_ms}',to_jsonb((meta#>>'{pi_approval_pause,started_ms}')::bigint-1200000)) WHERE company_id=$1 AND id=$2")
        .bind(f.company).bind(run).execute(&f.pool).await.unwrap();
    let (manual_status, manual_body) = f
        .request_path(
            &f.owner_token,
            &format!(
                "/api/company/companies/{}/external-adapter/reconcile",
                f.company
            ),
            json!({}),
        )
        .await;
    let waiting =
        hyper_stigmergy::company_os::external_adapter::reconcile_bridged_runs(&f.pool, f.company)
            .await;
    let pending_status: String =
        sqlx::query_scalar("SELECT status FROM agent_runs WHERE company_id=$1 AND id=$2")
            .bind(f.company)
            .bind(run)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    let pending_polls = polls.load(std::sync::atomic::Ordering::SeqCst);
    let pending_wakes = wakes.lock().await.len();
    let (decision_status, decision) = f
        .request_path(
            &f.owner_token,
            &format!(
                "/api/company/companies/{}/tool-call-approvals/decision",
                f.company
            ),
            json!({"approval_key":approval_key,"decision":"approve"}),
        )
        .await;
    let partial =
        hyper_stigmergy::company_os::external_adapter::reconcile_bridged_runs(&f.pool, f.company)
            .await;
    let partial_wakes = wakes.lock().await.len();
    let (native_status,native_decision)=f.request_path(&f.owner_token,
        &format!("/api/company/companies/{}/native-action-approvals/{native_id}/decision",f.company),
        json!({"schema":"hsm.company_os.native_action_approval_decision.v1","decision":"approve","semantic_digest":native_digest})).await;
    let continuation =
        hyper_stigmergy::company_os::external_adapter::reconcile_bridged_runs(&f.pool, f.company)
            .await;
    let finish =
        hyper_stigmergy::company_os::external_adapter::reconcile_bridged_runs(&f.pool, f.company)
            .await;
    let delivered = wakes.lock().await.clone();
    let final_status: String =
        sqlx::query_scalar("SELECT status FROM agent_runs WHERE company_id=$1 AND id=$2")
            .bind(f.company)
            .bind(run)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    let _ = stop.send(());
    server.await.unwrap();
    assert_eq!(inbox_status, StatusCode::OK, "{inbox}");
    assert_eq!(native_projection["action_type"], "native_action");
    assert_eq!(
        native_projection["native_action"]["tool_name"],
        "company_world_call"
    );
    assert!(!inbox.to_string().contains("approval-private-sentinel"));
    assert!(first.is_ok(), "{first:?}");
    assert_eq!(patch_status, StatusCode::CONFLICT, "{patch_body}");
    assert_eq!(
        patch_body["code"],
        "task_bound_run_lifecycle_writer_forbidden"
    );
    assert!(waiting.is_ok(), "{waiting:?}");
    assert!(manual_status.is_success(), "{manual_status}: {manual_body}");
    assert_eq!(pending_status, "running");
    assert_eq!(
        pending_wakes, 1,
        "pending approval must never renew inference authority"
    );
    assert_eq!(
        pending_polls, 1,
        "waiting does not poll Pi with an expired grant"
    );
    assert!(
        decision_status.is_success(),
        "{decision_status}: {decision}"
    );
    assert!(partial.is_ok(), "{partial:?}");
    assert_eq!(
        partial_wakes, 1,
        "every exact request must be decided before resuming"
    );
    assert!(
        native_status.is_success(),
        "{native_status}: {native_decision}"
    );
    assert!(continuation.is_ok(), "{continuation:?}");
    assert!(finish.is_ok(), "{finish:?}");
    assert_eq!(delivered.len(), 2);
    assert_eq!(delivered[1]["run_id"], json!(run));
    assert_eq!(delivered[1]["approval_continuation"], true);
    assert_eq!(final_status, "success");
}

#[sqlx::test(migrations = "./migrations")]
async fn pi_expired_execution_cannot_acquire_an_approval_pause(pool: PgPool) {
    use axum::{
        extract::Path,
        routing::{get, post},
        Json,
    };
    let _lock = ENV_LOCK.lock().await;
    let _transport = TransportEnvironment::new();
    let _pi = PiTestEnvironment::new();
    let f = Fixture::new(pool).await;
    let task = pi_task(&f).await;
    let request_id = Uuid::new_v4();
    let wakes = std::sync::Arc::new(tokio::sync::Mutex::new(Vec::<Value>::new()));
    let captured = wakes.clone();
    let status_wakes = wakes.clone();
    let polls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = polls.clone();
    let mock=Router::new().route("/wake",post(move |Json(value):Json<Value>| {
        let captured=captured.clone();async move{
            let id=value["run_id"].clone(); captured.lock().await.push(value);
            Json(json!({"status":"running","requestId":id}))
        }
    })).route("/bots/:company/:agent/run-status/:run",get(move |Path((_,_,run)):Path<(String,String,String)>|{
        let wakes=status_wakes.clone();let counted=counted.clone();async move{
            counted.fetch_add(1,std::sync::atomic::Ordering::SeqCst);
            if wakes.lock().await.len()>1 {Json(json!({"status":"answered","requestId":run,"answer":"Approved task completed."}))}
            else {Json(json!({"status":"waiting_for_approval","requestId":run,"approval_request_ids":[request_id]}))}
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        axum::serve(listener, mock)
            .with_graceful_shutdown(async {
                let _ = stopped.await;
            })
            .await
            .unwrap()
    });
    let mut wake = pi_wake(
        task,
        f.agent,
        json!({"runtime":"pi_durable","mode":"bridged","url":format!("http://{address}/wake"),"provider":"openrouter","model":"test-model","workspaceRoots":["/workspace"]}),
    );
    wake.actor = Some("human-owner".into());
    let result = hyper_stigmergy::company_os::external_adapter::dispatch_external_wake(
        &f.pool, f.company, wake,
    )
    .await;
    if result.is_err() {
        let _ = stop.send(());
        server.await.unwrap();
        panic!("admission: {result:?}");
    }
    let admitted = result.unwrap();
    let run = Uuid::parse_str(admitted["run"]["id"].as_str().unwrap()).unwrap();
    let approval_key = format!("approval:v1:{}", Uuid::new_v4().simple());
    sqlx::query("INSERT INTO company_approval_requests(id,company_id,risk_domain,risk_level,action_type,subject_type,subject_id,request_payload,policy_reason,status,requested_by,expires_at) VALUES($1,$2,'agent_tool_calls','high','tool_call','tool_call',$3,$4,'tool policy requires human approval','pending','owner',clock_timestamp()+interval '24 hours')")
        .bind(request_id).bind(f.company).bind(&approval_key).bind(json!({"schema":"hsm.company_os.tool_call_approval_request.v1","approval_key":approval_key,"tool_name":"company_world_call","run_id":run,"task_id":task,"effect_class":"internal_mutation","summary":"fixture exact approved write"})).execute(&f.pool).await.unwrap();
    sqlx::query("UPDATE agent_runs SET started_at=started_at-interval '20 minutes' WHERE company_id=$1 AND id=$2")
        .bind(f.company).bind(run).execute(&f.pool).await.unwrap();
    let reconciliation =
        hyper_stigmergy::company_os::external_adapter::reconcile_bridged_runs(&f.pool, f.company)
            .await;
    let status: String =
        sqlx::query_scalar("SELECT status FROM agent_runs WHERE company_id=$1 AND id=$2")
            .bind(f.company)
            .bind(run)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    let delivered = wakes.lock().await.len();
    let _ = stop.send(());
    server.await.unwrap();
    assert!(reconciliation.is_ok(), "{reconciliation:?}");
    assert_eq!(
        status, "error",
        "an exhausted inference budget cannot park behind approval"
    );
    assert_eq!(delivered, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn pi_invalid_task_reference_is_governed_without_foreign_effects(pool: PgPool) {
    let _lock = ENV_LOCK.lock().await;
    let _transport = TransportEnvironment::new();
    let _pi = PiTestEnvironment::new();
    let f = Fixture::new(pool).await;
    let foreign_company: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES($1,'Foreign fixture tenant') RETURNING id",
    )
    .bind(format!("foreign-pi-{}", Uuid::new_v4()))
    .fetch_one(&f.pool)
    .await
    .unwrap();
    let foreign_task: Uuid = sqlx::query_scalar("INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Foreign task','open',1) RETURNING id")
        .bind(foreign_company).fetch_one(&f.pool).await.unwrap();
    let path = format!("/api/company/companies/{}/external-adapter/wake", f.company);
    for task in [Uuid::new_v4(), foreign_task] {
        let (status,value)=f.request_path(&f.owner_token,&path,json!({"companyAgentId":f.agent,"taskId":task,"prompt":"Must not execute","adapterConfig":{"runtime":"pi_durable","mode":"bridged","url":"http://127.0.0.1:9/wake","provider":"openrouter","model":"test-model","workspaceRoots":["/workspace"]}})).await;
        assert_eq!(status, StatusCode::CONFLICT, "{value}");
    }
    let receipts: i64=sqlx::query_scalar("SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='external_adapter_wake_refused' AND payload->>'reason'='pi_durable_admission_refused'")
        .bind(f.company).fetch_one(&f.pool).await.unwrap();
    assert_eq!(
        receipts, 2,
        "missing/foreign task references require company-scoped refusal receipts"
    );
    let foreign_events: i64 =
        sqlx::query_scalar("SELECT count(*) FROM task_events WHERE task_id=$1")
            .bind(foreign_task)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert_eq!(
        foreign_events, 0,
        "the caller must not write a foreign tenant's task ledger"
    );
    let runs: i64 = sqlx::query_scalar("SELECT count(*) FROM agent_runs WHERE company_id=$1")
        .bind(f.company)
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert_eq!(runs, 0, "refused task references must not admit a run");
}
