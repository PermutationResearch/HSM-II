use super::*;
use crate::company_os::{openapi_connector, worker_environment_lease};
use axum::{http::HeaderMap, routing::post, Json as HttpJson};
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;

const TOOL: &str = "maintenance_post_dispatch";
const DISPATCH_TOKEN: &str = "dispatch-fixture-value";
const LOOKUP_TOKEN: &str = "rotated-lookup-fixture-value";

#[derive(Clone, Default)]
struct Orders(Arc<Mutex<Vec<Value>>>, bool, Arc<Mutex<u32>>);

fn contractor_auth(headers: &HeaderMap, order: &Value, token: &str) -> Result<(), StatusCode> {
    let (header, expected) = if order["classification"] == "Planned." {
        ("authorization", format!("Bearer {token}"))
    } else {
        ("x-contractor-key", token.to_owned())
    };
    if headers.get(header).and_then(|v| v.to_str().ok()) == Some(expected.as_str()) {
        Ok(())
    } else {
        Err(StatusCode::UNAUTHORIZED)
    }
}

async fn submit(
    axum::extract::State(orders): axum::extract::State<Orders>,
    headers: HeaderMap,
    HttpJson(order): HttpJson<Value>,
) -> Result<(StatusCode, HttpJson<Value>), StatusCode> {
    if orders.1 {
        contractor_auth(&headers, &order, DISPATCH_TOKEN)?;
    }
    let key = headers
        .get("idempotency-key")
        .and_then(|k| k.to_str().ok())
        .ok_or(StatusCode::BAD_REQUEST)?;
    let mut saved = orders.0.lock().unwrap();
    if saved.iter().any(|v| v["key"] == key) {
        return Err(StatusCode::CONFLICT);
    }
    let id = Uuid::new_v4();
    saved.push(json!({"key":key, "order":order, "id":id}));
    Ok((
        if orders.1 {
            StatusCode::ACCEPTED
        } else {
            StatusCode::CREATED
        },
        HttpJson(json!({"work_order_id":id, "confirmed":!orders.1})),
    ))
}

async fn lookup(
    axum::extract::State(orders): axum::extract::State<Orders>,
    axum::extract::Path(task): axum::extract::Path<Uuid>,
    headers: HeaderMap,
) -> Result<(StatusCode, HttpJson<Value>), StatusCode> {
    let saved = orders.0.lock().unwrap();
    let order = saved
        .iter()
        .find(|o| o["order"]["task"] == task.to_string())
        .ok_or(StatusCode::NOT_FOUND)?;
    contractor_auth(&headers, &order["order"], LOOKUP_TOKEN)?;
    let mut reads = orders.2.lock().unwrap();
    *reads += 1;
    let (status, state) = match *reads {
        1 => (StatusCode::ACCEPTED, "completed"),
        2 => (StatusCode::OK, "accepted"),
        _ => (StatusCode::OK, "completed"),
    };
    Ok((
        status,
        HttpJson(json!({"state":state,"work_order_id":order["id"],"echo":LOOKUP_TOKEN})),
    ))
}

async fn read_orders(
    axum::extract::State(orders): axum::extract::State<Orders>,
) -> HttpJson<Vec<Value>> {
    HttpJson(orders.0.lock().unwrap().clone())
}

// The caller holds the shared credential environment lock for the whole proof.
struct TestSigningKey(Option<std::ffi::OsString>);
const KEY_ENV: &str = "HSM_RUN_CAPABILITY_SIGNING_KEY";

impl TestSigningKey {
    fn install() -> Self {
        let previous = std::env::var_os(KEY_ENV);
        let bytes: [u8; 32] = rand::random();
        let encoded = company_os_run_capability::encode_base64_key_material(&bytes);
        std::env::set_var(KEY_ENV, encoded);
        Self(previous)
    }
}

impl Drop for TestSigningKey {
    fn drop(&mut self) {
        match self.0.take() {
            Some(value) => std::env::set_var(KEY_ENV, value),
            None => std::env::remove_var(KEY_ENV),
        }
    }
}

pub(super) async fn dispatch(
    case: &Workshop,
    task: Uuid,
    order: Value,
    commands: &str,
    deferred: bool,
) -> Value {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let orders = Orders(Default::default(), deferred, Default::default());
    let contractor = Router::new()
        .route("/openapi.json", axum::routing::get(|| async {
            HttpJson(json!({"openapi":"3.0.0","paths":{"/work-orders":{"post":{"operationId":"dispatch"}}}}))
        }))
        .route("/work-orders", post(submit).get(read_orders))
        .route("/work-orders/:task", axum::routing::get(lookup))
        .with_state(orders.clone());
    let lease = openapi_connector::security_tests::executor_lease_fixture(
        &case.pool,
        case.company,
        case.agent_id,
        task,
        &[TOOL.to_owned()],
    )
    .await;
    let (stop, done) = tokio::sync::oneshot::channel::<()>();
    let serve = async move {
        axum::serve(listener, contractor)
            .with_graceful_shutdown(async {
                let _ = done.await;
            })
            .await
            .unwrap();
    };
    let workflow = async {
        let base = format!("http://contractor.test:{}", addr.port());
        let ingest = format!("/api/company/companies/{}/openapi/ingest", case.company);
        let mut source = json!({"spec_url":format!("{base}/openapi.json"),"base_url_override":base,
            "connector_name":"maintenance","auth_scheme":"none",
            "reconciliation":{"dispatch":{"mode":"operation_lookup_v1","method":"GET","path":"/work-orders/{operation_id}",
            "operation_id_arg":"task","state_pointer":"/state","accepted_values":["completed","accepted"],"failed_values":["failed"]}}});
        if deferred {
            let origin = openapi_connector::canonical_origin(&base).unwrap();
            sqlx::query("INSERT INTO connector_accounts(id,company_id,provider,account_ref,auth_state,config_meta)
                         VALUES($1,$2,'maintenance',$3,$4,$5)")
                .bind(task).bind(case.company).bind(task.to_string())
                .bind(json!({"access_token":DISPATCH_TOKEN}))
                .bind(json!({"allowed_origins":[origin]}))
                .execute(&case.pool).await.unwrap();
            source["credential_key"] = json!("maintenance");
            source["auth_scheme"] = json!(if order["classification"] == "Planned." {
                "bearer"
            } else {
                "api_key_header"
            });
            source["api_key_header"] = json!("X-Contractor-Key");
        }
        source["reconciliation"]["dispatch"]["base_url"] = json!("https://different.example");
        let (code, body) = call(&case.app, "POST", &ingest, &case.human, source.clone()).await;
        assert_eq!(
            code,
            StatusCode::UNPROCESSABLE_ENTITY,
            "origin override: {body}"
        );
        source["reconciliation"]["dispatch"]
            .as_object_mut()
            .unwrap()
            .remove("base_url");
        let (code, body) = call(&case.app, "POST", &ingest, &case.human, source).await;
        assert_eq!(code, StatusCode::OK, "ingest: {body}");
        assert_eq!(body["ingested"], 1);
        let key = format!("dispatch-{task}");
        let request = json!({"args":order,"task_id":task,"run_id":lease.context.owner.run_id,
            "idempotency_key":key});
        let tool_path = format!("/api/company/companies/{}/tools/{TOOL}/call", case.company);
        let _key = TestSigningKey::install();
        let invoke = |body: Value| {
            request_with_lease(
                &case.app,
                "POST",
                &tool_path,
                &case.agent,
                body,
                Some(&lease.context.owner),
            )
        };
        let (status, pending) = invoke(request.clone()).await;
        assert_eq!(
            status,
            StatusCode::PRECONDITION_REQUIRED,
            "proposal: {pending}"
        );
        assert_eq!(pending["executed"], false);
        let root = format!(
            "/api/company/companies/{}/tool-call-approvals",
            case.company
        );
        let list = format!("{root}/pending");
        let decide = format!("{root}/decision");
        let (status, refused) = call(&case.app, "GET", &list, &case.agent, Value::Null).await;
        assert!(
            matches!(status, StatusCode::FORBIDDEN | StatusCode::UNAUTHORIZED),
            "agent inbox: {refused}"
        );
        let (status, inbox) = call(&case.app, "GET", &list, &case.human, Value::Null).await;
        assert_eq!(status, StatusCode::OK, "human inbox: {inbox}");
        let proposal = &inbox["requests"][0];
        assert_eq!(proposal["args"], order);
        assert_eq!(
            proposal["approval_request_id"],
            pending["approval_request_id"]
        );
        assert_eq!(proposal["approval_key"], pending["approval_key"]);
        assert_eq!(proposal["run_id"], request["run_id"]);
        assert_eq!(proposal["task_id"], request["task_id"]);
        let mut decision = json!({"approval_key":proposal["approval_key"],
            "approval_request_id":Uuid::new_v4(),"decision":"approve","reason":"Confirm reviewed maintenance order"});
        let (status, stale) = call(&case.app, "POST", &decide, &case.human, decision.clone()).await;
        assert_eq!(status, StatusCode::CONFLICT, "stale review: {stale}");
        decision["approval_request_id"] = proposal["approval_request_id"].clone();
        let (status, denied) =
            call(&case.app, "POST", &decide, &case.agent, decision.clone()).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "agent must not approve: {denied}"
        );
        let (status, approved) = call(&case.app, "POST", &decide, &case.human, decision).await;
        assert_eq!(status, StatusCode::OK, "approval: {approved}");
        assert_eq!(approved["status"], "approved");
        assert!(approved["receipt_event_id"].is_string());
        assert!(
            orders.0.lock().unwrap().is_empty(),
            "approval alone must not dispatch"
        );
        let authority = format!(
            "approval:{}",
            approved["approval_request_id"].as_str().unwrap()
        );
        let (status, body) = call(&case.app,"POST",commands,&case.agent,
            json!({"command":{"command":"resolve","body":{"option_key":"dispatch","mode":"automated","decided_by":"owner",
                "authority_ref":authority,"decided_at":chrono::Utc::now()}}})).await;
        assert_eq!(status, StatusCode::OK, "resolution: {body}");

        // Changing the order cannot consume the approved request.
        let mut changed = request.clone();
        changed["args"]["classification"] = if order["classification"] == "Planned." {
            json!("Unplanned.")
        } else {
            json!("Planned.")
        };
        changed["idempotency_key"] = json!(format!("changed-{task}"));
        let (status, amended) = invoke(changed.clone()).await;
        assert_eq!(
            status,
            StatusCode::PRECONDITION_REQUIRED,
            "amendment: {amended}"
        );
        assert_ne!(
            amended["approval_request_id"],
            approved["approval_request_id"]
        );
        let (status, rejected) = call(&case.app,"POST",&decide,&case.human,
            json!({"approval_key":amended["approval_key"], "approval_request_id":amended["approval_request_id"],
                   "decision":"reject","reason":"Only the reviewed classification is approved"})).await;
        assert_eq!(status, StatusCode::OK, "reject: {rejected}");
        assert_eq!(rejected["status"], "rejected");
        let (status, refused) = invoke(changed).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "rejected change: {refused}");
        assert_eq!(refused["executed"], false);
        assert!(orders.0.lock().unwrap().is_empty());

        let (status, response) = if deferred {
            let path = format!("/api/company/companies/{}/openapi/execute", case.company);
            let mut alternate = request.clone();
            alternate["tool_key"] = json!(TOOL);
            request_with_lease(
                &case.app,
                "POST",
                &path,
                &case.agent,
                alternate,
                Some(&lease.context.owner),
            )
            .await
        } else {
            invoke(request.clone()).await
        };
        assert_eq!(
            status,
            if deferred {
                StatusCode::ACCEPTED
            } else {
                StatusCode::CREATED
            },
            "dispatch: {response}"
        );
        let evidence = &response["executor_response"]["evidence"];
        assert_eq!(
            evidence["settlement_state"],
            if deferred {
                "reconcile_required"
            } else {
                "committed"
            }
        );
        let lineage = evidence["lineage"].clone();
        if deferred {
            let id = lineage["execution_id"].as_str().unwrap();
            let path = format!(
                "/api/company/companies/{}/tools/executions/{id}/reconcile",
                case.company
            );
            sqlx::query("UPDATE connector_accounts SET config_meta='{}' WHERE id=$1")
                .bind(task)
                .execute(&case.pool)
                .await
                .unwrap();
            let (code, _) = call(&case.app, "POST", &path, &case.human, json!({})).await;
            assert_eq!(
                code,
                StatusCode::FORBIDDEN,
                "revoked origin must block lookup"
            );
            sqlx::query("UPDATE connector_accounts SET config_meta=$2,auth_state=$3 WHERE id=$1")
                .bind(task).bind(json!({"allowed_origins":[openapi_connector::canonical_origin(&base).unwrap()]}))
                .bind(json!({"access_token":LOOKUP_TOKEN}))
                .execute(&case.pool).await.unwrap();
            for expected in [
                StatusCode::BAD_GATEWAY,
                StatusCode::BAD_GATEWAY,
                StatusCode::OK,
                StatusCode::CONFLICT,
            ] {
                let (code, body) = call(&case.app, "POST", &path, &case.human, json!({})).await;
                assert_eq!(code, expected, "reconcile: {body}");
                assert!(!body.to_string().contains(LOOKUP_TOKEN));
                if code == StatusCode::OK {
                    assert_eq!(body["reconciliation"]["settlement_state"], "committed");
                    assert_eq!(body["reconciliation"]["mutation_redispatched"], false);
                    let proof: Json<Value> = sqlx::query_scalar("SELECT payload FROM governance_events WHERE company_id=$1 AND id=$2 AND subject_id=$3 AND action='authored_tool_effect_reconciled'")
                      .bind(case.company).bind(body["reconciliation"]["receipt_id"].as_str().unwrap().parse::<Uuid>().unwrap()).bind(id).fetch_one(&case.pool).await.unwrap();
                    assert_eq!(proof["lineage"]["approval"], lineage["approval"]);
                    assert_eq!(proof["lineage"]["input_digest"], lineage["input_digest"]);
                    assert_eq!(proof["operation_id"], task.to_string());
                    assert!(!proof.to_string().contains(LOOKUP_TOKEN));
                    let persisted: Value = sqlx::query_scalar(
                        "SELECT to_jsonb(e) FROM company_tool_executions e WHERE id=$1",
                    )
                    .bind(id.parse::<Uuid>().unwrap())
                    .fetch_one(&case.pool)
                    .await
                    .unwrap();
                    for token in [LOOKUP_TOKEN, DISPATCH_TOKEN] {
                        assert!(
                            !persisted.to_string().contains(token),
                            "credential leaked into execution"
                        );
                    }
                }
            }
            assert_eq!(*orders.2.lock().unwrap(), 3);
        }
        assert_eq!(
            lineage["approval"]["approval_request_id"],
            approved["approval_request_id"]
        );
        assert_eq!(lineage["input_digest"], proposal["input_digest"]);
        assert_eq!(lineage["run_id"], request["run_id"]);
        assert!(lineage["approval"]["consumed_receipt_id"].is_string());
        let actual: Vec<Value> = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(format!("http://{addr}/work-orders"))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(
            actual,
            vec![json!({"key":key,"order":order,"id":response["result"]["work_order_id"]})]
        );
        stop.send(()).unwrap();
        lineage
    };
    let (_, lineage) = tokio::join!(
        serve,
        openapi_connector::WORK_ORDER_LISTENER.scope(addr, workflow)
    );
    worker_environment_lease::begin_cleanup(&case.pool, &lease.context.owner, "completed")
        .await
        .unwrap();
    worker_environment_lease::finish_cleanup(&case.pool, &lease.context.owner)
        .await
        .unwrap();
    lineage
}
