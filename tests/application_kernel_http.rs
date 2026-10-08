//! Real PostgreSQL acceptance through the production Company OS application HTTP API.
use axum::{
    body::{to_bytes, Body},
    http::Request,
    Router,
};
use chrono::Duration;
use hsm_api_contract::extension::{
    CapabilityGrant, CapabilityToken, EffectClass, ExtensionResourceScope,
};
use hyper_stigmergy::company_os::extension_transport::company_os_lifecycle_router;
use hyper_stigmergy::company_os::extension_trust::{self, CapabilityTokenContext, ExtensionRow};
use serde_json::{json, Value};
use sqlx::{postgres::PgPoolOptions, PgPool};
use std::path::PathBuf;
use tower::ServiceExt;
use uuid::Uuid;

struct Fixture {
    company: Uuid,
    extension: ExtensionRow,
    context: CapabilityTokenContext,
    token: CapabilityToken,
}

fn resource() -> ExtensionResourceScope {
    ExtensionResourceScope::Exact {
        resource_type: "extension_state".into(),
        resource_id: "applications/counter".into(),
    }
}

async fn token(pool: &PgPool, fixture: &Fixture, write: bool) -> CapabilityToken {
    let mut grants = vec![CapabilityGrant {
        capability: "state:read".into(),
        effect: EffectClass::ReadOnly,
        resources: vec![resource()],
    }];
    if write {
        grants.push(CapabilityGrant {
            capability: "state:write".into(),
            effect: EffectClass::DatabaseMutation,
            resources: vec![resource()],
        });
    }
    extension_trust::mint_capability_token(
        pool,
        fixture.extension.id,
        fixture.context,
        &grants,
        Duration::minutes(10),
    )
    .await
    .unwrap()
}

async fn fixture(pool: &PgPool) -> Fixture {
    let migrations = std::env::var("HSM_COMMITTED_MIGRATIONS_DIR")
        .unwrap_or_else(|_| format!("{}/migrations", env!("CARGO_MANIFEST_DIR")));
    sqlx::migrate::Migrator::new(std::path::Path::new(&migrations))
        .await
        .unwrap()
        .run(pool)
        .await
        .unwrap();
    let company = sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,'Application Kernel Acceptance') RETURNING id")
        .bind(format!("application-kernel-{}",Uuid::new_v4())).fetch_one(pool).await.unwrap();
    let manifest = json!({
        "apiVersion":"hsm.extension.manifest.v1","kind":"Extension",
        "metadata":{"id":"ext.application.acceptance","version":"1.0.0","publisher":"application-test"},
        "spec":{"type":"wasi_component","protocol":"hsm-extension/1",
          "capabilities":[
            {"id":"state:read","effect":"read_only","idempotencyRequired":false,"verificationRequired":false},
            {"id":"state:write","effect":"database_mutation","idempotencyRequired":true,"verificationRequired":true}],
          "permissions":{},"schemas":{},"lifecycle":{},"governance":{}}
    });
    let staged = extension_trust::register_extension(
        pool,
        company,
        &manifest,
        &extension_trust::canonical_manifest_hash(&manifest),
        false,
        &[],
    )
    .await
    .unwrap();
    extension_trust::grant_capabilities(pool, company, staged.id, &["state:read", "state:write"])
        .await
        .unwrap();
    extension_trust::transition_extension(pool, company, staged.id, "reviewed", None)
        .await
        .unwrap();
    let extension = extension_trust::transition_extension(
        pool,
        company,
        staged.id,
        "trusted",
        Some("operator@example.test"),
    )
    .await
    .unwrap();
    let run = sqlx::query_scalar("INSERT INTO agent_runs(company_id,status,external_system) VALUES($1,'running','application-test') RETURNING id")
        .bind(company).fetch_one(pool).await.unwrap();
    let context = CapabilityTokenContext {
        company_id: company,
        principal_id: Uuid::new_v4(),
        task_id: None,
        run_id: Some(run),
    };
    let grants = [
        CapabilityGrant {
            capability: "state:read".into(),
            effect: EffectClass::ReadOnly,
            resources: vec![resource()],
        },
        CapabilityGrant {
            capability: "state:write".into(),
            effect: EffectClass::DatabaseMutation,
            resources: vec![resource()],
        },
    ];
    let token = extension_trust::mint_capability_token(
        pool,
        extension.id,
        context,
        &grants,
        Duration::minutes(10),
    )
    .await
    .unwrap();
    Fixture {
        company,
        extension,
        context,
        token,
    }
}

#[derive(Clone)]
struct HttpHost {
    app: Router,
    company: Uuid,
}

fn host(pool: &PgPool, fixture: &Fixture) -> HttpHost {
    let provenance =
        PathBuf::from("/private/tmp").join(format!("application-http-{}", Uuid::new_v4()));
    HttpHost {
        app: company_os_lifecycle_router().with_state(hyper_stigmergy::console::ConsoleState::new(
            provenance,
            Some(pool.clone()),
        )),
        company: fixture.company,
    }
}

async fn invoke(
    host: &HttpHost,
    token: &CapabilityToken,
    expected: Option<i64>,
    action: Value,
) -> Result<Value, String> {
    let input = json!({"operation":"application","namespace":"applications","applicationId":"counter","expectedVersion":expected,"action":action});
    let payload = json!({"invocationId":Uuid::new_v4(),"token":token,"input":input});
    let response = host
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/company/companies/{}/extensions/applications",
                    host.company
                ))
                .header("content-type", "application/json")
                .body(Body::from(payload.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    let result: Value = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| panic!("HTTP {status} returned a non-JSON application response"));
    if status.is_success() {
        Ok(result)
    } else {
        Err(result["error"]
            .as_str()
            .unwrap_or("application HTTP request failed")
            .to_owned())
    }
}

fn install(amount: i64, initial: Option<i64>, expected: i64) -> Value {
    let increment = json!({"op":"add","left":{"op":"state","pointer":""},"right":{"op":"literal","value":amount}});
    let mut action = json!({"action":"install","program":{"schema":"hsm.company_os.application.v1","functions":{"increment":{"output":increment,"next_state":increment}}},
        "checks":[{"function":"increment","input":null,"state":0,"expected_output":expected,"expected_state":expected}]});
    if let Some(initial) = initial {
        action["initial_state"] = json!(initial);
    }
    action
}
fn call() -> Value {
    json!({"action":"call","function":"increment","input":null})
}
fn version(result: &Value) -> i64 {
    result["entry"]["valueVersion"].as_i64().unwrap()
}
async fn inspect(host: &HttpHost, token: &CapabilityToken) -> Value {
    use base64::Engine;
    let encoded =
        base64::engine::general_purpose::STANDARD.encode(serde_json::to_vec(token).unwrap());
    let response = host.app.clone().oneshot(Request::builder()
        .method("GET")
        .uri(format!("/api/company/companies/{}/extensions/applications?namespace=applications&applicationId=counter",host.company))
        .header("x-hsm-extension-capability-token",encoded)
        .body(Body::empty()).unwrap()).await.unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    assert!(
        status.is_success(),
        "application GET inspection returned HTTP {status}"
    );
    serde_json::from_slice(&bytes).unwrap()
}

#[sqlx::test(migrations = false)]
async fn application_kernel_retains_code_and_state_across_host_restart_update_and_recovery(
    pool: PgPool,
) {
    let fixture = fixture(&pool).await;
    let first_host = host(&pool, &fixture);
    assert!(inspect(&first_host, &fixture.token).await["entry"].is_null());
    let installed = invoke(&first_host, &fixture.token, None, install(1, Some(0), 1))
        .await
        .unwrap();
    let called = invoke(
        &first_host,
        &fixture.token,
        Some(version(&installed)),
        call(),
    )
    .await
    .unwrap();
    assert_eq!(called["output"], json!(1));
    let saved_version = version(&called);
    drop(first_host);
    // A separately connected pool and newly constructed host have no shared
    // runtime caches; accepted code and state must be reconstructed from PG.
    let reopened_pool = PgPoolOptions::new()
        .max_connections(2)
        .connect_with((*pool.connect_options()).clone())
        .await
        .unwrap();
    let restarted = host(&reopened_pool, &fixture);
    let restored = inspect(&restarted, &fixture.token).await;
    assert_eq!(restored["entry"]["value"]["state"], json!(1));
    assert_eq!(version(&restored), saved_version);
    let retained_call = invoke(&restarted, &fixture.token, Some(saved_version), call())
        .await
        .unwrap();
    assert_eq!(retained_call["output"], json!(2));
    let updated = invoke(
        &restarted,
        &fixture.token,
        Some(version(&retained_call)),
        install(2, None, 2),
    )
    .await
    .unwrap();
    assert_eq!(updated["activeRevision"], json!(2));
    assert_eq!(updated["entry"]["value"]["state"], json!(2));
    let changed_call = invoke(&restarted, &fixture.token, Some(version(&updated)), call())
        .await
        .unwrap();
    assert_eq!(changed_call["output"], json!(4));
    let before_failure = inspect(&restarted, &fixture.token).await;
    assert!(invoke(
        &restarted,
        &fixture.token,
        Some(version(&changed_call)),
        install(100, None, 99)
    )
    .await
    .unwrap_err()
    .contains("outcome check failed"));
    assert_eq!(
        inspect(&restarted, &fixture.token).await,
        before_failure,
        "failed candidate must not activate or mutate state"
    );
    assert!(
        invoke(&restarted, &fixture.token, Some(version(&updated)), call())
            .await
            .unwrap_err()
            .contains("CAS conflict")
    );
    assert_eq!(
        inspect(&restarted, &fixture.token).await,
        before_failure,
        "stale CAS must not mutate state"
    );
    let rolled = invoke(
        &restarted,
        &fixture.token,
        Some(version(&changed_call)),
        json!({"action":"rollback"}),
    )
    .await
    .unwrap();
    assert_eq!(rolled["activeRevision"], json!(1));
    assert_eq!(rolled["entry"]["value"]["state"], json!(4));
    let recovered = invoke(&restarted, &fixture.token, Some(version(&rolled)), call())
        .await
        .unwrap();
    assert_eq!(
        recovered["output"],
        json!(5),
        "rollback restores the earlier function while retaining application data"
    );
    let before_preview = inspect(&restarted, &fixture.token).await;
    let mut preview = install(3, None, 3);
    preview["action"] = json!("preview");
    let reader = token(&reopened_pool, &fixture, false).await;
    let previewed = invoke(&restarted, &reader, Some(version(&recovered)), preview)
        .await
        .unwrap();
    assert_eq!(previewed["mutated"], json!(false));
    assert_eq!(inspect(&restarted, &fixture.token).await, before_preview);
    let checkpoint = invoke(
        &restarted,
        &fixture.token,
        Some(version(&recovered)),
        json!({"action":"checkpoint","name":"before-extra-call"}),
    )
    .await
    .unwrap();
    let extra = invoke(
        &restarted,
        &fixture.token,
        Some(version(&checkpoint)),
        call(),
    )
    .await
    .unwrap();
    assert_eq!(extra["output"], json!(6));
    let restored = invoke(
        &restarted,
        &fixture.token,
        Some(version(&extra)),
        json!({"action":"restore","name":"before-extra-call"}),
    )
    .await
    .unwrap();
    assert_eq!(restored["entry"]["value"]["state"], json!(5));
    assert_eq!(restored["activeRevision"], json!(1));
    let event = json!({"action":"event","event":{"event_id":"increment-once","function":"increment","input":null}});
    let emitted = invoke(
        &restarted,
        &fixture.token,
        Some(version(&restored)),
        event.clone(),
    )
    .await
    .unwrap();
    assert_eq!(emitted["output"], json!(6));
    let before_replay = inspect(&restarted, &fixture.token).await;
    let replayed = invoke(&restarted, &fixture.token, Some(version(&restored)), event)
        .await
        .unwrap();
    assert_eq!(replayed["output"], json!(6));
    assert_eq!(replayed["replayed"], json!(true));
    assert_eq!(inspect(&restarted, &fixture.token).await, before_replay);
    let scheduled = invoke(&restarted, &fixture.token, Some(version(&emitted)), json!({"action":"schedule","schedule":{"id":"one-shot","function":"increment","input":null,"next_due_ms":0}})).await.unwrap();
    let ticked = invoke(
        &restarted,
        &fixture.token,
        Some(version(&scheduled)),
        json!({"action":"tick"}),
    )
    .await
    .unwrap();
    assert_eq!(ticked["entry"]["value"]["state"], json!(7));
    let before_second_tick = inspect(&restarted, &fixture.token).await;
    let again = invoke(
        &restarted,
        &fixture.token,
        Some(version(&ticked)),
        json!({"action":"tick"}),
    )
    .await
    .unwrap();
    assert_eq!(again["mutated"], json!(false));
    assert_eq!(
        inspect(&restarted, &fixture.token).await,
        before_second_tick
    );
    reopened_pool.close().await;
}

#[sqlx::test(migrations = false)]
async fn application_kernel_refuses_read_only_and_revoked_authority_with_receipts(pool: PgPool) {
    let fixture = fixture(&pool).await;
    let host = host(&pool, &fixture);
    let installed = invoke(&host, &fixture.token, None, install(1, Some(0), 1))
        .await
        .unwrap();
    let before = inspect(&host, &fixture.token).await;
    let reader = token(&pool, &fixture, false).await;
    assert!(invoke(&host, &reader, Some(version(&installed)), call())
        .await
        .is_err());
    assert_eq!(inspect(&host, &fixture.token).await, before);
    let revoked = token(&pool, &fixture, true).await;
    extension_trust::revoke_capability_token(
        &pool,
        fixture.company,
        Uuid::parse_str(&revoked.token_id).unwrap(),
    )
    .await
    .unwrap();
    assert!(invoke(&host, &revoked, Some(version(&installed)), call())
        .await
        .is_err());
    assert_eq!(inspect(&host, &fixture.token).await, before);
    let refusals: i64 = sqlx::query_scalar("SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='extension_application_refused' AND subject_id=$2")
        .bind(fixture.company).bind(fixture.extension.id.to_string()).fetch_one(&pool).await.unwrap();
    assert!(
        refusals >= 2,
        "read-only and revoked calls must each leave refusal evidence, observed {refusals}"
    );
}

fn tracker_install(reminders: bool) -> Value {
    let customer = json!({"id":"ada","name":"Ada","email":"ada@example.test"});
    let state = json!({"records":{"customers":[customer.clone()]}});
    let mut program = json!({"schema":"hsm.company_os.application.v1",
      "models":{"customers":{"fields":{"name":{"kind":"string","required":true},"email":{"kind":"string"}}}},
      "screens":[{"id":"customer_table","title":"Customers","kind":"table","model":"customers","fields":["name","email"]},
                 {"id":"customer_form","title":"Customer intake","kind":"form","model":"customers","fields":["name","email"],"submit_function":"save_customer"}],
      "functions":{"save_customer":{"output":{"op":"input","pointer":""},"next_state":{"op":"record_upsert","model":"customers","record":{"op":"input","pointer":""}}},
                   "list_customers":{"output":{"op":"records","model":"customers"}}}});
    let mut checks = vec![
        json!({"function":"save_customer","input":customer,"state":{},"expected_output":customer,"expected_state":state}),
        json!({"function":"list_customers","input":null,"state":state,"expected_output":[customer],"expected_state":state}),
    ];
    if reminders {
        let reminder =
            json!({"id":"follow_up_ada","customer":"ada","due_at":"2026-10-09T09:00:00Z"});
        let extended = json!({"records":{"customers":[customer],"reminders":[reminder.clone()]}});
        program["models"]["reminders"] = json!({"fields":{"customer":{"kind":"reference","required":true,"references":"customers"},"due_at":{"kind":"string","required":true}}});
        program["functions"]["save_reminder"] = json!({"output":{"op":"input","pointer":""},"next_state":{"op":"record_upsert","model":"reminders","record":{"op":"input","pointer":""}}});
        program["functions"]["list_reminders"] =
            json!({"output":{"op":"records","model":"reminders"}});
        checks.push(json!({"function":"save_reminder","input":reminder,"state":state,"expected_output":reminder,"expected_state":extended}));
        checks.push(json!({"function":"list_reminders","input":null,"state":extended,"expected_output":[reminder],"expected_state":extended}));
    }
    let mut action = json!({"action":"install","program":program,"checks":checks});
    if !reminders {
        action["initial_state"] = json!({});
    }
    action
}

#[sqlx::test(migrations = false)]
async fn customer_tracker_preserves_customers_when_extended_with_follow_up_reminders(pool: PgPool) {
    let fixture = fixture(&pool).await;
    let first = host(&pool, &fixture);
    let installed = invoke(&first, &fixture.token, None, tracker_install(false))
        .await
        .unwrap();
    let customer = json!({"id":"ada","name":"Ada","email":"ada@example.test"});
    let saved = invoke(
        &first,
        &fixture.token,
        Some(version(&installed)),
        json!({"action":"call","function":"save_customer","input":customer}),
    )
    .await
    .unwrap();
    assert_eq!(saved["output"], customer);
    drop(first);
    let reopened_pool = PgPoolOptions::new()
        .max_connections(2)
        .connect_with((*pool.connect_options()).clone())
        .await
        .unwrap();
    let restarted = host(&reopened_pool, &fixture);
    let restored = inspect(&restarted, &fixture.token).await;
    assert_eq!(
        restored["entry"]["value"]["state"]["records"]["customers"],
        json!([customer])
    );
    assert_eq!(
        restored["entry"]["value"]["revisions"][0]["program"]["screens"][1]["submit_function"],
        json!("save_customer")
    );
    let extended = invoke(
        &restarted,
        &fixture.token,
        Some(version(&saved)),
        tracker_install(true),
    )
    .await
    .unwrap();
    let reminder = json!({"id":"follow_up_ada","customer":"ada","due_at":"2026-10-09T09:00:00Z"});
    let reminded = invoke(
        &restarted,
        &fixture.token,
        Some(version(&extended)),
        json!({"action":"call","function":"save_reminder","input":reminder}),
    )
    .await
    .unwrap();
    assert_eq!(
        reminded["entry"]["value"]["state"]["records"]["customers"],
        json!([customer])
    );
    assert_eq!(
        reminded["entry"]["value"]["state"]["records"]["reminders"],
        json!([reminder])
    );
    let before_failure = inspect(&restarted, &fixture.token).await;
    let mut incompatible = tracker_install(true);
    incompatible["program"]["models"]["customers"]["fields"]["phone"] =
        json!({"kind":"string","required":true});
    // Candidate checks pass on the new schema so rejection specifically proves
    // existing customer data cannot be reinterpreted without migration.
    for check in incompatible["checks"].as_array_mut().unwrap() {
        for key in ["state", "expected_state"] {
            if let Some(rows) = check
                .get_mut(key)
                .and_then(|state| state.get_mut("records"))
                .and_then(|records| records.get_mut("customers"))
                .and_then(Value::as_array_mut)
            {
                for row in rows {
                    row["phone"] = json!("555-0100");
                }
            }
        }
        if check["function"] == "save_customer" {
            check["input"]["phone"] = json!("555-0100");
            check["expected_output"]["phone"] = json!("555-0100");
        }
        if check["function"] == "list_customers" {
            check["expected_output"][0]["phone"] = json!("555-0100");
        }
    }
    let refusal = invoke(
        &restarted,
        &fixture.token,
        Some(version(&reminded)),
        incompatible,
    )
    .await
    .unwrap_err();
    assert!(
        refusal.contains("requires migration"),
        "schema update refused for unexpected reason: {refusal}"
    );
    assert_eq!(inspect(&restarted, &fixture.token).await, before_failure);
    let mut trigger_program = tracker_install(true);
    trigger_program["program"]["functions"]["record_saved"] = json!({
        "output":{"op":"input","pointer":"/after/id"},
        "next_state":{"op":"object","fields":{
            "records":{"op":"state","pointer":"/records"},
            "last_saved":{"op":"input","pointer":"/after/id"}}}});
    let trigger_state =
        json!({"records":{"customers":[customer.clone()],"reminders":[reminder.clone()]}});
    trigger_program["checks"].as_array_mut().unwrap().push(json!({
        "function":"record_saved","input":{"after":customer},"state":trigger_state,
        "expected_output":"ada","expected_state":{"records":trigger_state["records"],"last_saved":"ada"}}));
    let with_function = invoke(
        &restarted,
        &fixture.token,
        Some(version(&reminded)),
        trigger_program,
    )
    .await
    .unwrap();
    let triggered = invoke(&restarted, &fixture.token, Some(version(&with_function)), json!({"action":"trigger","trigger":{"id":"customer_saved","model":"customers","function":"record_saved"}})).await.unwrap();
    let changed_customer = json!({"id":"ada","name":"Ada Lovelace","email":"ada@example.test"});
    let updated_customer = invoke(
        &restarted,
        &fixture.token,
        Some(version(&triggered)),
        json!({"action":"call","function":"save_customer","input":changed_customer}),
    )
    .await
    .unwrap();
    assert_eq!(
        updated_customer["entry"]["value"]["state"]["last_saved"],
        json!("ada")
    );
    assert_eq!(
        updated_customer["entry"]["value"]["state"]["records"]["customers"],
        json!([changed_customer])
    );
    assert_eq!(
        updated_customer["entry"]["value"]["state"]["records"]["reminders"],
        json!([reminder])
    );
    reopened_pool.close().await;
}

#[sqlx::test(migrations = false)]
async fn preview_refuses_removing_a_scheduled_function_without_publishing(pool: PgPool) {
    let fixture = fixture(&pool).await;
    let host = host(&pool, &fixture);
    let installed = invoke(&host, &fixture.token, None, install(1, Some(0), 1))
        .await
        .unwrap();
    let scheduled = invoke(&host, &fixture.token, Some(version(&installed)), json!({
        "action":"schedule", "schedule":{"id":"retained","function":"increment","input":null,"next_due_ms":0}
    })).await.unwrap();
    let before = inspect(&host, &fixture.token).await;
    let mut candidate = install(1, None, 1);
    candidate["action"] = json!("preview");
    let function = candidate["program"]["functions"]["increment"].clone();
    candidate["program"]["functions"] = json!({"replacement":function});
    candidate["checks"][0]["function"] = json!("replacement");
    let result = invoke(&host, &fixture.token, Some(version(&scheduled)), candidate).await;
    assert!(
        matches!(result, Err(ref message) if message.contains("missing application function")),
        "preview must reject a candidate that breaks its retained schedule: {result:?}"
    );
    assert_eq!(
        inspect(&host, &fixture.token).await,
        before,
        "rejected preview must not publish state or code"
    );
    let refusals: i64 = sqlx::query_scalar("SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='extension_application_refused'")
        .bind(fixture.company).fetch_one(&pool).await.unwrap();
    assert!(refusals > 0, "rejected preview must emit a refusal receipt");
}

#[path = "application_kernel_http/admission.rs"]
mod admission;
