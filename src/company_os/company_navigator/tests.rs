//! Database-backed contract tests for the Company Navigator: catalogue gate,
//! full lifecycle, Radar hand-off, capability gaps, safe mode, and the entity
//! resolver. Everything goes through the public HTTP seams.

use axum::{
    body::{to_bytes, Body},
    http::{Method, Request, StatusCode},
    Router,
};
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

use crate::company_os::http_api::VerifiedMutationAdmission;
use crate::company_os::work_package_governance::{
    hash_principal_token, PRINCIPAL_TOKEN_HEADER, SCOPE_TASKS,
};
use crate::console::ConsoleState;

struct Actor {
    name: String,
    token: String,
    admission: VerifiedMutationAdmission,
}

async fn company(pool: &PgPool, slug: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id")
        .bind(slug)
        .bind(format!("Navigator {slug}"))
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn principal(pool: &PgPool, company_id: Uuid, name: &str, role: &str) -> (Uuid, String) {
    let principal_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,$3,'active') RETURNING id",
    )
    .bind(company_id)
    .bind(name)
    .bind(role)
    .fetch_one(pool)
    .await
    .unwrap();
    let token = format!("hsmp_navigator_{name}_{company_id}");
    sqlx::query(
        r#"INSERT INTO company_principal_tokens(
               company_id,principal,token_hash,created_by,principal_kind,principal_id
           ) VALUES($1,$2,$3,'test','company_agent',$4)"#,
    )
    .bind(company_id)
    .bind(name)
    .bind(hash_principal_token(&token))
    .bind(principal_id)
    .execute(pool)
    .await
    .unwrap();
    (principal_id, token)
}

/// A principal admitted for `SCOPE_TASKS` mutations (delegation from a root
/// owner), mirroring the Outcome Radar test seed.
async fn task_actor(pool: &PgPool, company_id: Uuid, name: &str, role: &str) -> Actor {
    let (principal_id, token) = principal(pool, company_id, name, role).await;
    let grantor = format!("{name}-delegation-root");
    let grantor_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'owner','active') RETURNING id",
    )
    .bind(company_id)
    .bind(&grantor)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO company_delegations(
               company_id,grantor,grantee,action_scope,expires_at,
               grantor_kind,grantor_id,grantee_kind,grantee_id
           ) VALUES($1,$2,$3,$4,now()+interval '1 hour','company_agent',$5,'company_agent',$6)"#,
    )
    .bind(company_id)
    .bind(&grantor)
    .bind(name)
    .bind(SCOPE_TASKS)
    .bind(grantor_id)
    .bind(principal_id)
    .execute(pool)
    .await
    .unwrap();
    Actor {
        name: name.to_owned(),
        token,
        admission: VerifiedMutationAdmission {
            company_id,
            actor: name.to_owned(),
            platform_authority: false,
        },
    }
}

async fn human_task_actor(pool: &PgPool, company_id: Uuid, name: &str, role: &str) -> Actor {
    // Humans reach the approval route through the human-approval lane; the
    // delegation table cannot grant a human membership task scope.
    let authority = crate::company_os::tool_call_approvals::seed_test_human_decision_authority(
        pool, company_id, name, role,
    )
    .await;
    // Match the principal name issued by the production human-token function.
    let actor = format!("human-membership:{}", authority.membership_id);
    let token_id =
        Uuid::parse_str(authority.governance["principal_token_id"].as_str().unwrap()).unwrap();
    sqlx::query("UPDATE company_principal_tokens SET principal=$2 WHERE id=$1")
        .bind(token_id)
        .bind(&actor)
        .execute(pool)
        .await
        .expect("bind the canonical human membership principal");
    Actor {
        name: actor.clone(),
        token: authority.principal_token,
        admission: VerifiedMutationAdmission {
            company_id,
            actor,
            platform_authority: false,
        },
    }
}

fn app(pool: &PgPool) -> Router {
    super::router()
        .merge(crate::company_os::outcome_radar::router())
        .merge(crate::company_os::capability_home::router())
        .with_state(ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-company-navigator-tests"),
            Some(pool.clone()),
        ))
}

async fn call(
    app: &Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
    admission: Option<&VerifiedMutationAdmission>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header(PRINCIPAL_TOKEN_HEADER, token);
    }
    let mut request = match body {
        Some(body) => builder
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    };
    if let Some(admission) = admission {
        request.extensions_mut().insert(admission.clone());
    }
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| json!({"raw": String::from_utf8_lossy(&bytes)}))
    };
    (status, value)
}

async fn get(app: &Router, uri: &str, token: &str) -> (StatusCode, Value) {
    call(app, Method::GET, uri, Some(token), None, None).await
}

async fn post(app: &Router, uri: &str, actor: &Actor, body: Value) -> (StatusCode, Value) {
    call(
        app,
        Method::POST,
        uri,
        Some(&actor.token),
        Some(&actor.admission),
        Some(body),
    )
    .await
}

fn base(company_id: Uuid) -> String {
    format!("/api/company/companies/{company_id}/navigator")
}

async fn receipt_actions(pool: &PgPool, company_id: Uuid) -> Vec<String> {
    sqlx::query_scalar("SELECT action FROM governance_events WHERE company_id=$1 ORDER BY action")
        .bind(company_id)
        .fetch_all(pool)
        .await
        .unwrap()
}

async fn task_count(pool: &PgPool, company_id: Uuid) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM tasks WHERE company_id=$1")
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn catalogue_and_explain_require_a_read_principal(pool: PgPool) {
    let company_id = company(&pool, "navigator-catalogue").await;
    let (_, token) = principal(&pool, company_id, "reader", "owner").await;
    let app = app(&pool);
    let base = base(company_id);

    let (status, _) = call(
        &app,
        Method::GET,
        &format!("{base}/capabilities"),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, body) = get(&app, &format!("{base}/capabilities"), &token).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["schema"], super::CATALOGUE_SCHEMA);
    assert_eq!(body["company_id"], json!(company_id));
    assert!(body["routes"]["actions"]["plan"]
        .as_str()
        .unwrap()
        .ends_with("/navigator/actions/plan"));
    let capabilities = body["capabilities"].as_array().unwrap();
    assert!(capabilities
        .iter()
        .any(|c| c["id"] == "property.lease.renewal"));
    assert!(capabilities.iter().any(|c| c["id"] == "navigator.context"));

    let (status, body) = get(
        &app,
        &format!("{base}/capabilities/property.lease.renewal/explain"),
        &token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["step"], "explain");
    assert_eq!(body["lifecycle"]["available"], true);
    assert!(body["entity_types"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["kind"] == "lease" && e["binding"] == "by_reference"));

    let (status, _) = get(
        &app,
        &format!("{base}/capabilities/no.such/explain"),
        &token,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn full_lifecycle_creates_one_task_with_receipts_and_context_joins(pool: PgPool) {
    let company_id = company(&pool, "navigator-lifecycle").await;
    let planner = human_task_actor(&pool, company_id, "planner", "owner").await;
    let approver = human_task_actor(&pool, company_id, "approver", "owner").await;
    let (_, reader_token) = principal(&pool, company_id, "lifecycle-reader", "agent").await;
    let app = app(&pool);
    let base = base(company_id);

    let plan_body = json!({
        "capability_id": "property.lease.renewal",
        "input": {
            "property_ref": "property:velora-12",
            "lease_ref": "4B-2026",
            "resident_ref": "resident:jane-doe",
            "intent": "Renew lease 4B before 2026-10-01",
            "evidence_refs": ["mail:thread-1"]
        },
        "owner_persona": "operator",
        "priority": 70
    });
    let (status, planned) = post(
        &app,
        &format!("{base}/actions/plan"),
        &planner,
        plan_body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{planned}");
    assert_eq!(planned["schema"], super::lifecycle::ACTION_SCHEMA);
    assert_eq!(planned["step"], "plan");
    assert_eq!(planned["status"], "planned");
    let action_id = planned["action_id"].as_str().unwrap().to_owned();
    assert_eq!(action_id.len(), 64);
    let bindings = planned["entity_bindings"].as_array().unwrap();
    let canonical = bindings
        .iter()
        .map(|b| b["canonical_ref"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    assert_eq!(
        canonical,
        ["lease:4B-2026", "property:velora-12", "resident:jane-doe"]
    );
    assert!(bindings.iter().all(|b| b["status"] == "by_reference"));
    assert_eq!(planned["approval"]["required"], true);
    assert_eq!(planned["approval"]["status"], "pending");
    assert!(planned["next_action"]
        .as_str()
        .unwrap()
        .starts_with("preview"));

    // Same input → same action, no second planned receipt.
    let (status, replanned) =
        post(&app, &format!("{base}/actions/plan"), &planner, plan_body).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(replanned["action_id"], action_id);
    let planned_receipts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action=$2 AND subject_id=$3",
    )
    .bind(company_id)
    .bind(super::RECEIPT_PLANNED)
    .bind(&action_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(planned_receipts, 1);

    // Execute before approval is refused and points at the next step.
    let (status, refused) = post(
        &app,
        &format!("{base}/actions/{action_id}/execute"),
        &planner,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["error"], "navigator_action_approval_required");
    assert_eq!(task_count(&pool, company_id).await, 0);

    let (status, previewed) = post(
        &app,
        &format!("{base}/actions/{action_id}/preview"),
        &planner,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{previewed}");
    assert_eq!(previewed["status"], "previewed");
    assert!(previewed["changed_state"]["task_preview"]["title"].is_string());

    // Separation of duties: the planner cannot approve its own action.
    let (status, denied) = post(
        &app,
        &format!("{base}/actions/{action_id}/approve"),
        &planner,
        json!({"decision":"approve"}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
    assert_eq!(
        denied["error"],
        "navigator_action_approval_separation_required"
    );
    let separation_receipt: String = sqlx::query_scalar(
        "SELECT payload->>'reason' FROM governance_events WHERE company_id=$1 AND action='navigator_action_approval_refused' AND subject_id=$2 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(company_id)
    .bind(&action_id)
    .fetch_one(&pool)
    .await
    .expect("self-approval separation refusal receipt");
    assert_eq!(
        separation_receipt,
        "navigator_action_approval_separation_required"
    );
    assert!(!receipt_actions(&pool, company_id)
        .await
        .iter()
        .any(|action| action == super::RECEIPT_APPROVED));

    let (status, approved) = post(
        &app,
        &format!("{base}/actions/{action_id}/approve"),
        &approver,
        json!({"decision":"approve","note":"Reviewed with the owner"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{approved}");
    assert_eq!(approved["status"], "approved");
    assert_eq!(approved["approval"]["status"], "approved");
    assert_eq!(approved["approval"]["decided_by"], approver.name);

    let (status, executed) = post(
        &app,
        &format!("{base}/actions/{action_id}/execute"),
        &planner,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{executed}");
    assert_eq!(executed["status"], "executed");
    assert_eq!(executed["idempotent"], false);
    let task_id = Uuid::parse_str(executed["changed_state"]["task_id"].as_str().unwrap()).unwrap();

    let (status, again) = post(
        &app,
        &format!("{base}/actions/{action_id}/execute"),
        &planner,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(again["idempotent"], true);
    assert_eq!(again["changed_state"]["task_id"], json!(task_id));
    assert_eq!(task_count(&pool, company_id).await, 1);

    let (status, verified) = post(
        &app,
        &format!("{base}/actions/{action_id}/verify"),
        &planner,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{verified}");
    assert_eq!(verified["status"], "verified");
    let checks = verified["evidence"]["verification"].as_array().unwrap();
    assert!(!checks.is_empty());
    assert!(checks.iter().all(|c| c["passed"] == true), "{checks:?}");
    assert!(verified["next_action"]
        .as_str()
        .unwrap()
        .starts_with("track task #"));

    let (status, fetched) = get(&app, &format!("{base}/actions/{action_id}"), &reader_token).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(fetched["status"], "verified");
    assert_eq!(fetched["receipt_ids"].as_array().unwrap().len(), 5);

    let (sqlx::types::Json(refs),): (sqlx::types::Json<Value>,) =
        sqlx::query_as("SELECT capability_refs FROM tasks WHERE id=$1 AND company_id=$2")
            .bind(task_id)
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let refs = refs.as_array().unwrap();
    assert!(refs
        .iter()
        .any(|r| r["kind"] == "ticket" && r["ref"] == format!("navigator:{action_id}")));
    assert!(refs
        .iter()
        .any(|r| r["kind"] == "label" && r["ref"] == "entity:property:velora-12"));
    let actions = receipt_actions(&pool, company_id).await;
    for expected in [
        super::RECEIPT_PLANNED,
        super::lifecycle::RECEIPT_PREVIEWED,
        super::RECEIPT_APPROVED,
        super::RECEIPT_EXECUTED,
        super::lifecycle::RECEIPT_VERIFIED,
        "task_created",
    ] {
        assert!(
            actions.iter().any(|a| a == expected),
            "missing {expected} in {actions:?}"
        );
    }

    // The by-reference property now joins to its task and action through the ledger.
    let (status, context) = get(
        &app,
        &format!("{base}/context?ref=property:velora-12"),
        &reader_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{context}");
    assert_eq!(context["resolution"]["status"], "by_reference");
    assert_eq!(context["related"]["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(context["related"]["tasks"][0]["id"], json!(task_id));
    assert_eq!(context["related"]["actions"][0]["action_id"], action_id);

    let (status, context) = get(
        &app,
        &format!("{base}/context?ref=task:{task_id}"),
        &reader_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{context}");
    assert_eq!(context["resolution"]["status"], "resolved");
    assert!(context["resolution"]["root"]["entity_refs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r == "property:velora-12"));
    assert_eq!(context["related"]["actions"][0]["action_id"], action_id);

    let (status, list) = get(&app, &format!("{base}/actions"), &reader_token).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["summary"]["count"], 1);
    assert_eq!(list["summary"]["executed"], 1);

    // Executed actions no longer appear in Radar.
    let (status, radar) = get(
        &app,
        &format!("/api/company/companies/{company_id}/intelligence/outcome-radar"),
        &reader_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{radar}");
    assert!(radar["opportunities"]
        .as_array()
        .unwrap()
        .iter()
        .all(|o| !o["id"].as_str().unwrap().starts_with("navigator:")));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn approved_action_surfaces_in_radar_and_accept_executes_once(pool: PgPool) {
    let company_id = company(&pool, "navigator-radar").await;
    let planner = task_actor(&pool, company_id, "radar-planner", "agent").await;
    let approver = human_task_actor(&pool, company_id, "radar-approver", "admin").await;
    let app = app(&pool);
    let base = base(company_id);
    let radar_uri = format!("/api/company/companies/{company_id}/intelligence/outcome-radar");

    let (status, planned) = post(
        &app,
        &format!("{base}/actions/plan"),
        &planner,
        json!({
            "capability_id": "property.maintenance.triage",
            "input": {"property_ref": "velora-12", "unit_ref": "4B", "intent": "Leak under the kitchen sink"}
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{planned}");
    let action_id = planned["action_id"].as_str().unwrap().to_owned();
    let (status, approved) = post(
        &app,
        &format!("{base}/actions/{action_id}/approve"),
        &approver,
        json!({"decision":"approve"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{approved}");

    let (status, radar) = get(&app, &radar_uri, &planner.token).await;
    assert_eq!(status, StatusCode::OK, "{radar}");
    let opportunity = radar["opportunities"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["kind"] == "navigator_approved_action")
        .cloned()
        .expect("approved navigator action proposed in Radar");
    assert_eq!(opportunity["id"], planned["radar_id"]);
    assert_eq!(opportunity["source"], "company_navigator");
    assert!(opportunity["evidence_refs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e == &json!(format!("navigator_action:{action_id}"))));
    assert!(opportunity["evidence_refs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e == "entity:property:velora-12"));
    assert_eq!(opportunity["requires_human"], true);

    let radar_id = opportunity["id"].as_str().unwrap();
    let (status, decided) = post(
        &app,
        &format!("{radar_uri}/{radar_id}/decision"),
        &approver,
        json!({"decision":"accept"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{decided}");
    let task_id = Uuid::parse_str(decided["task_id"].as_str().unwrap()).unwrap();

    let (status, action) = get(&app, &format!("{base}/actions/{action_id}"), &planner.token).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(action["status"], "executed");
    assert_eq!(action["changed_state"]["task_id"], json!(task_id));

    let (status, again) = post(
        &app,
        &format!("{base}/actions/{action_id}/execute"),
        &planner,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(again["idempotent"], true);
    assert_eq!(again["changed_state"]["task_id"], json!(task_id));
    assert_eq!(task_count(&pool, company_id).await, 1);

    let (_, radar) = get(&app, &radar_uri, &planner.token).await;
    assert!(radar["opportunities"]
        .as_array()
        .unwrap()
        .iter()
        .all(|o| o["id"] != radar_id));
}

/// Review finding AG-3: `role` on a model-backed agent is a job title, not
/// authority. A model-backed admin is refused, and a plain agent token remains
/// ineligible even when its adapter is detached; an active owner human can approve.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn a_model_backed_admin_cannot_approve_navigator_action(pool: PgPool) {
    let company_id = company(&pool, "navigator-ag3-approve").await;
    let planner = task_actor(&pool, company_id, "ag3-planner", "agent").await;
    let approver = task_actor(&pool, company_id, "ag3-approver", "admin").await;
    sqlx::query(
        "UPDATE company_agents SET adapter_type='claude_code' WHERE company_id=$1 AND name=$2",
    )
    .bind(company_id)
    .bind(approver.name.as_str())
    .execute(&pool)
    .await
    .expect("wire the admin-titled approver to a model adapter");
    let app = app(&pool);
    let base = base(company_id);

    let (status, planned) = post(
        &app,
        &format!("{base}/actions/plan"),
        &planner,
        json!({
            "capability_id": "property.maintenance.triage",
            "input": {"property_ref": "velora-12", "unit_ref": "4B", "intent": "Leak under the kitchen sink"}
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{planned}");
    let action_id = planned["action_id"].as_str().unwrap().to_owned();

    let (status, refused) = post(
        &app,
        &format!("{base}/actions/{action_id}/approve"),
        &approver,
        json!({"decision":"approve"}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(
        refused["error"],
        "this approval requires an active, device-authorized human membership"
    );
    let refusal_reason: String = sqlx::query_scalar(
        "SELECT payload->>'reason' FROM governance_events
         WHERE company_id=$1 AND action='navigator_action_approval_refused'
           AND subject_id=$2 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(company_id)
    .bind(&action_id)
    .fetch_one(&pool)
    .await
    .expect("navigator approval refusal receipt");
    assert_eq!(refusal_reason, "approval_human_membership_required");
    let actions = receipt_actions(&pool, company_id).await;
    assert!(
        !actions.iter().any(|a| a == super::RECEIPT_APPROVED),
        "a refused approval must not write an approval receipt: {actions:?}"
    );

    // Positive control: an active owner human membership clears this exact gate.
    let human_owner = human_task_actor(&pool, company_id, "ag3-human-owner", "owner").await;
    let (status, approved) = post(
        &app,
        &format!("{base}/actions/{action_id}/approve"),
        &human_owner,
        json!({"decision":"approve"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{approved}");
    assert_eq!(approved["status"], "approved");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn capability_gaps_deduplicate_and_become_radar_work(pool: PgPool) {
    let company_id = company(&pool, "navigator-gaps").await;
    let agent = task_actor(&pool, company_id, "gap-agent", "agent").await;
    let approver = human_task_actor(&pool, company_id, "gap-approver", "owner").await;
    let app = app(&pool);
    let base = base(company_id);

    let (status, first) = post(
        &app,
        &format!("{base}/actions/plan"),
        &agent,
        json!({
            "capability_id": null,
            "input": {"property_ref": "property:velora-12", "intent": "Schedule the elevator inspection for Velora tower"},
            "business_impact": "Certificate lapses on 2026-10-15",
            "owner_persona": "operator"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["status"], "gap");
    assert_eq!(first["recorded"], true);
    assert_eq!(first["frequency"], 1);
    assert_eq!(first["missing"]["kind"], "capability");
    assert!(first["suggested_capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s == "property.inspection.schedule"));
    let fingerprint = first["fingerprint"].as_str().unwrap().to_owned();
    let radar_id = first["radar_id"].as_str().unwrap().to_owned();

    let (status, second) = post(
        &app,
        &format!("{base}/actions/plan"),
        &agent,
        json!({
            "input": {"property_ref": "property:velora-12", "intent": "schedule ELEVATOR inspection, velora tower!!"}
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{second}");
    assert_eq!(second["fingerprint"], fingerprint);
    assert_eq!(second["frequency"], 2);
    assert_eq!(second["radar_id"], radar_id);

    let (status, other) = post(
        &app,
        &format!("{base}/actions/plan"),
        &agent,
        json!({
            "capability_id": "property.does.not.exist",
            "input": {"intent": "Anything at all"}
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{other}");
    assert_ne!(other["fingerprint"], fingerprint);

    let (status, coverage) = get(&app, &format!("{base}/coverage"), &agent.token).await;
    assert_eq!(status, StatusCode::OK, "{coverage}");
    assert_eq!(coverage["schema"], super::coverage::COVERAGE_SCHEMA);
    assert_eq!(coverage["capability_gaps"]["open"], 2);
    assert_eq!(coverage["capability_gaps"]["top"][0]["frequency"], 2);
    assert_eq!(coverage["capability_gaps"]["top"][0]["radar_id"], radar_id);
    assert!(coverage["domains"]
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d["domain"] == "property" && d["status"] == "unavailable"));
    assert!(coverage["cannot_perform"].as_array().unwrap().len() >= 2);

    // Capability Home carries the same map as an additive key.
    let (status, home) = get(
        &app,
        &format!("/api/company/companies/{company_id}/capability-home"),
        &agent.token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{home}");
    assert_eq!(
        home["schema"],
        crate::company_os::capability_home::CAPABILITY_HOME_SCHEMA_V1
    );
    assert_eq!(home["coverage"]["capability_gaps"]["open"], 2);

    let radar_uri = format!("/api/company/companies/{company_id}/intelligence/outcome-radar");
    let (status, radar) = get(&app, &radar_uri, &agent.token).await;
    assert_eq!(status, StatusCode::OK, "{radar}");
    let gap = radar["opportunities"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == radar_id)
        .cloned()
        .expect("gap proposed in Radar");
    assert_eq!(gap["kind"], "capability_gap");
    assert!(gap["summary"].as_str().unwrap().contains("Attempted 2"));
    assert!(gap["summary"]
        .as_str()
        .unwrap()
        .contains("Certificate lapses"));
    assert!(gap["evidence_refs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e == &json!(format!("capability_gap:{fingerprint}"))));

    let (status, decided) = post(
        &app,
        &format!("{radar_uri}/{radar_id}/decision"),
        &approver,
        json!({"decision":"accept"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{decided}");
    let task_id = Uuid::parse_str(decided["task_id"].as_str().unwrap()).unwrap();
    let title: String = sqlx::query_scalar("SELECT title FROM tasks WHERE id=$1")
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(title.starts_with("Close capability gap"), "{title}");
    assert_eq!(task_count(&pool, company_id).await, 1);

    let (_, coverage) = get(&app, &format!("{base}/coverage"), &agent.token).await;
    assert_eq!(coverage["capability_gaps"]["open"], 1);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn safe_mode_blocks_planning_without_writing_receipts(pool: PgPool) {
    let company_id = company(&pool, "navigator-safe-mode").await;
    let agent = task_actor(&pool, company_id, "safe-agent", "agent").await;
    let (_, owner_token) = principal(&pool, company_id, "safe-owner", "owner").await;
    let app = app(&pool);
    let base = base(company_id);
    // Safe mode is enabled through its governed route (receipt-backed), the
    // same way the Capability Home suite does; the table's constraints reject
    // a bare insert on purpose.
    let (status, toggled) = call(
        &app,
        Method::POST,
        &format!("/api/company/companies/{company_id}/capability-home/safe-mode"),
        Some(&owner_token),
        None,
        Some(json!({"enabled": true, "reason": "incident drill"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{toggled}");
    assert_eq!(toggled["safe_mode"]["enabled"], true);
    let receipts_before: i64 =
        sqlx::query_scalar("SELECT count(*) FROM governance_events WHERE company_id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .unwrap();

    let (status, blocked) = post(
        &app,
        &format!("{base}/actions/plan"),
        &agent,
        json!({
            "capability_id": "property.lease.renewal",
            "input": {"property_ref": "velora-12", "lease_ref": "4B", "intent": "Renew"}
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{blocked}");
    assert_eq!(blocked["status"], "blocked_safe_mode");
    assert!(blocked["receipt_ids"].as_array().unwrap().is_empty());
    assert!(blocked["changed_state"]["task_preview"]["title"].is_string());

    let (status, gap) = post(
        &app,
        &format!("{base}/actions/plan"),
        &agent,
        json!({"input": {"intent": "Something nobody can do"}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{gap}");
    assert_eq!(gap["status"], "gap");
    assert_eq!(gap["recorded"], false);

    let receipts_after: i64 =
        sqlx::query_scalar("SELECT count(*) FROM governance_events WHERE company_id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        receipts_after, receipts_before,
        "safe mode must not write navigator receipts"
    );

    let (_, catalogue) = get(&app, &format!("{base}/capabilities"), &agent.token).await;
    let lease = catalogue["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "property.lease.renewal")
        .unwrap();
    assert_eq!(lease["readiness"]["status"], "blocked_safe_mode");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn context_resolves_clients_by_alias_and_joins_requests_and_mail(pool: PgPool) {
    let company_id = company(&pool, "navigator-context").await;
    let (_, token) = principal(&pool, company_id, "context-reader", "owner").await;
    let customer_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_customers(company_id,name,email,external_ref) VALUES($1,'Jane Doe','jane@example.com','crm-77') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO customer_requests(company_id,customer_id,title,source,source_ref,request_type) VALUES($1,$2,'Lease question','email','thread:t-1','support')",
    )
    .bind(company_id)
    .bind(customer_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO company_email_operator_queue(company_id,mailbox,thread_id,message_id,from_address,subject,body_text)
           VALUES($1,'ops@velora.example','t-1','m-1','Jane@Example.com','Lease question','When does my lease renew?')"#,
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .unwrap();
    let app = app(&pool);
    let base = base(company_id);

    let (status, context) = get(
        &app,
        &format!("{base}/context?ref=client:email:JANE@example.com"),
        &token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{context}");
    assert_eq!(context["schema"], super::context::CONTEXT_SCHEMA);
    assert_eq!(context["resolution"]["status"], "resolved");
    assert_eq!(context["resolution"]["root"]["id"], json!(customer_id));
    let aliases = context["aliases"].as_array().unwrap();
    assert!(aliases.iter().any(|a| a == "client:email:jane@example.com"));
    assert!(aliases.iter().any(|a| a == "client:external:crm-77"));
    assert_eq!(context["related"]["requests"].as_array().unwrap().len(), 1);
    assert_eq!(context["related"]["messages"].as_array().unwrap().len(), 1);
    assert!(context["coverage"]["domains"]
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d["domain"] == "deal" && d["status"] == "unavailable"));

    let (status, same) = get(
        &app,
        &format!("{base}/context?ref=client:external:crm-77"),
        &token,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(same["resolution"]["root"]["id"], json!(customer_id));

    let (status, thread) = get(&app, &format!("{base}/context?ref=thread:t-1"), &token).await;
    assert_eq!(status, StatusCode::OK, "{thread}");
    assert_eq!(thread["resolution"]["root"]["type"], "thread");
    assert_eq!(thread["resolution"]["root"]["message_count"], 1);
    assert_eq!(thread["related"]["clients"][0]["id"], json!(customer_id));

    let (status, search) = get(&app, &format!("{base}/context?q=jane"), &token).await;
    assert_eq!(status, StatusCode::OK, "{search}");
    assert_eq!(search["resolution"]["status"], "candidates");
    assert!(!search["resolution"]["candidates"]
        .as_array()
        .unwrap()
        .is_empty());

    let (status, missing) = get(
        &app,
        &format!("{base}/context?ref=client:email:nobody@example.com"),
        &token,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(missing["resolution"]["status"], "unresolved");

    let (status, _) = get(&app, &format!("{base}/context?ref=spaceship:1"), &token).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = get(&app, &format!("{base}/context"), &token).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}
