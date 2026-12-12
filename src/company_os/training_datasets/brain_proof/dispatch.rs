use super::*;
use crate::company_os::{openapi_connector, worker_environment_lease};
use axum::{http::HeaderMap, routing::post, Json as HttpJson};
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;

const TOOL: &str = "maintenance.dispatch";

#[derive(Clone, Default)]
struct Orders(Arc<Mutex<Vec<Value>>>);

async fn submit(
    axum::extract::State(orders): axum::extract::State<Orders>,
    headers: HeaderMap,
    HttpJson(order): HttpJson<Value>,
) -> Result<(StatusCode, HttpJson<Value>), StatusCode> {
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
        StatusCode::CREATED,
        HttpJson(json!({"work_order_id":id, "confirmed":true})),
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

pub(super) async fn dispatch(case: &Workshop, task: Uuid, order: Value, commands: &str) -> Value {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let orders = Orders::default();
    let contractor = Router::new()
        .route("/work-orders", post(submit).get(read_orders))
        .with_state(orders.clone());
    let meta = json!({"source_kind":"openapi","provider_key":"maintenance",
        "base_url":format!("http://contractor.test:{}",addr.port()),
        "path":"/work-orders","method":"POST","auth_scheme":"none"});
    sqlx::query(
        "INSERT INTO company_tool_catalog(company_id,tool_key,display_name,schema,meta,active)
        VALUES($1,$2,'Dispatch maintenance','{}',$3,true)
        ON CONFLICT(company_id,tool_key) DO UPDATE SET meta=EXCLUDED.meta",
    )
    .bind(case.company)
    .bind(TOOL)
    .bind(Json(meta))
    .execute(&case.pool)
    .await
    .unwrap();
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
            "approval_request_id":Uuid::new_v4(),"decision":"approve","reason":"Confirm scheduled maintenance"});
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
        changed["args"]["classification"] = json!("Unplanned.");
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
                   "decision":"reject","reason":"Scheduled maintenance only"})).await;
        assert_eq!(status, StatusCode::OK, "reject: {rejected}");
        assert_eq!(rejected["status"], "rejected");
        let (status, refused) = invoke(changed).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "rejected change: {refused}");
        assert_eq!(refused["executed"], false);
        assert!(orders.0.lock().unwrap().is_empty());

        let (status, response) = invoke(request.clone()).await;
        assert_eq!(status, StatusCode::CREATED, "dispatch: {response}");
        let evidence = &response["executor_response"]["evidence"];
        assert_eq!(evidence["settlement_state"], "committed");
        let lineage = evidence["lineage"].clone();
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
