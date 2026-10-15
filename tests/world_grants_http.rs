#![cfg(feature = "living-world")]
//! Public HTTP policy sequences with actual admission and human device authority.
use axum::{
    body::Body,
    http::{Request, StatusCode},
    Router,
};
use hyper_stigmergy::{
    company_os::work_package_governance::{hash_principal_token, known_scopes},
    console::{console_router, ConsoleState},
};
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

static ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const BEARER: &str = "world-http-policy-test-bearer";

struct TransportEnvironment(Vec<(&'static str, Option<String>)>);
impl TransportEnvironment {
    fn new() -> Self {
        let names = [
            "HSM_COMPANY_API_BEARER_TOKEN",
            "HSM_COMPANY_API_ALLOW_NO_AUTH",
        ];
        let previous = names
            .iter()
            .map(|name| (*name, std::env::var(name).ok()))
            .collect();
        std::env::set_var(names[0], BEARER);
        std::env::remove_var(names[1]);
        Self(previous)
    }
}
impl Drop for TransportEnvironment {
    fn drop(&mut self) {
        for (name, previous) in &self.0 {
            match previous {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
    }
}

// Seed only initial authority/state; every policy decision and execution uses HTTP.
async fn seed_human(pool: &PgPool, company_id: Uuid, actor: &str, role: &str) -> String {
    let identity_id = Uuid::new_v4();
    let membership_id = Uuid::new_v4();
    let device_id = Uuid::new_v4();
    let authorization_id = Uuid::new_v4();
    let token_id = Uuid::new_v4();
    let token = format!("hsmp_test_human_{}", Uuid::new_v4().simple());
    let token_hash = hash_principal_token(&token);
    let thumbprint = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());

    sqlx::query("INSERT INTO human_identities(id,display_name) VALUES($1,$2)")
        .bind(identity_id)
        .bind(format!("Test {actor}"))
        .execute(pool)
        .await
        .expect("seed human identity");
    sqlx::query(
        "INSERT INTO company_human_memberships(id,company_id,human_identity_id,role,approved_by_principal_kind,approved_by_principal_id) VALUES($1,$2,$3,$4,'company_agent',$5)",
    )
    .bind(membership_id)
    .bind(company_id)
    .bind(identity_id)
    .bind(role)
    .bind(Uuid::nil())
    .execute(pool)
    .await
    .expect("seed human membership");
    sqlx::query(
        "INSERT INTO human_devices(id,human_identity_id,display_name,public_key_base64,key_thumbprint) VALUES($1,$2,'test device','AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=',$3)",
    )
    .bind(device_id)
    .bind(identity_id)
    .bind(thumbprint)
    .execute(pool)
    .await
    .expect("seed human device");
    sqlx::query(
        "INSERT INTO company_device_authorizations(id,company_id,membership_id,device_id,approved_by_principal_kind,approved_by_principal_id,approval_source) VALUES($1,$2,$3,$4,'company_agent',$5,'owner_approval')",
    )
    .bind(authorization_id)
    .bind(company_id)
    .bind(membership_id)
    .bind(device_id)
    .bind(Uuid::nil())
    .execute(pool)
    .await
    .expect("seed device authorization");
    sqlx::query(
        r#"INSERT INTO company_principal_tokens
             (id,company_id,principal,token_hash,created_by,principal_kind,principal_id,
              device_authorization_id,authorization_version,expires_at)
           VALUES($1,$2,$3,$4,'test','human_membership',$5,$6,1,clock_timestamp()+interval '1 hour')"#,
    )
    .bind(token_id)
    .bind(company_id)
    .bind(format!("human-membership:{membership_id}"))
    .bind(token_hash)
    .bind(membership_id)
    .bind(authorization_id)
    .execute(pool)
    .await
    .expect("seed human principal token");

    token
}

async fn seed_agent(pool: &PgPool, company_id: Uuid) -> (Uuid, String) {
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("SELECT company_agent_seed_owner($1,'owner')")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    let agent: Uuid =
        sqlx::query_scalar("SELECT id FROM company_agents WHERE company_id=$1 AND name='owner'")
            .bind(company_id)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    sqlx::query("SELECT company_work_package_policy_bootstrap($1,$2)")
        .bind(company_id)
        .bind(agent)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("SELECT company_delegation_expire_sweep($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    let scopes: Vec<&str> = known_scopes()
        .into_iter()
        .filter(|scope| *scope != "*")
        .collect();
    sqlx::query("SELECT company_delegation_bootstrap_seed($1,'owner',$2,$3::text[],$4)")
        .bind(company_id)
        .bind(agent)
        .bind(scopes)
        .bind(json!({"created_by":"company_creation_bootstrap"}))
        .execute(&mut *tx)
        .await
        .unwrap();
    let token = format!("hsmp_world_http_{}", Uuid::new_v4().simple());
    sqlx::query("SELECT company_principal_token_issue($1,'owner',$2,720::bigint,'owner','company_agent',$3)").bind(company_id).bind(hash_principal_token(&token)).bind(agent).execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    (agent, token)
}

struct Fixture {
    app: Router,
    pool: PgPool,
    company: Uuid,
    agent: Uuid,
    agent_token: String,
    owner_token: String,
    caller_token: String,
}
impl Fixture {
    async fn new(pool: PgPool) -> Self {
        let company = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,'World HTTP tests') RETURNING id",
        )
        .bind(format!("world-http-{}", Uuid::new_v4()))
        .fetch_one(&pool)
        .await
        .unwrap();
        let (agent, agent_token) = seed_agent(&pool, company).await;
        let owner_token = seed_human(&pool, company, "human-owner", "owner").await;
        let caller_token = seed_human(&pool, company, "human-caller", "admin").await;
        let app = console_router(ConsoleState::new(
            "/private/tmp/world-http-tests".into(),
            Some(pool.clone()),
        ));
        let fixture = Self {
            app,
            pool,
            company,
            agent,
            agent_token,
            owner_token,
            caller_token,
        };
        for (source, example) in [
            (
                "(defn put! [k v] (state-put! k v))",
                json!({"args":["safe/example",1],"expect":1,"expect_writes":[{"key":"safe/example","value":1}]}),
            ),
            (
                "(defn delete! [k] (state-delete! k))",
                json!({"args":["safe/example"],"state":{"safe/example":1},"expect":null,"expect_writes":[{"key":"safe/example","value":null}]}),
            ),
        ] {
            let proposal = fixture
                .ok(
                    &fixture.agent_token,
                    "definitions",
                    json!({"source":source,"examples":[example]}),
                )
                .await;
            fixture
                .ok(
                    &fixture.owner_token,
                    &format!(
                        "definitions/{}/decision",
                        proposal["version"]["id"].as_str().unwrap()
                    ),
                    json!({"decision":"accept"}),
                )
                .await;
        }
        fixture
    }
    async fn request(&self, token: &str, suffix: &str, body: Value) -> (StatusCode, Value) {
        self.request_path(
            token,
            &format!("/api/company/companies/{}/world/{suffix}", self.company),
            body,
        )
        .await
    }
    async fn request_path(&self, token: &str, path: &str, body: Value) -> (StatusCode, Value) {
        self.request_method("POST", token, path, body).await
    }
    async fn request_method(
        &self,
        method: &str,
        token: &str,
        path: &str,
        body: Value,
    ) -> (StatusCode, Value) {
        let response = self
            .app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .header("authorization", format!("Bearer {BEARER}"))
                    .header("x-hsm-principal-token", token)
                    .header("x-hsm-principal-company-id", self.company.to_string())
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes)
                .unwrap_or_else(|_| panic!("HTTP {status}: {}", String::from_utf8_lossy(&bytes))),
        )
    }
    async fn ok(&self, token: &str, suffix: &str, body: Value) -> Value {
        let (status, response) = self.request(token, suffix, body).await;
        assert!(status.is_success(), "{suffix}: {status}: {response}");
        response
    }
    async fn grant(&self, name: &str, calls: i64, writes: i64, ttl: i64) -> Uuid {
        let response = self.ok(&self.owner_token, "grants", json!({"agent_id":self.agent,"name":name,"key_prefix":"safe/","ttl_seconds":ttl,"call_budget":calls,"write_budget":writes})).await;
        Uuid::parse_str(response["grant_id"].as_str().unwrap()).unwrap()
    }
    async fn value(&self, key: &str) -> Option<Value> {
        sqlx::query_scalar("SELECT value FROM company_world_state WHERE company_id=$1 AND key=$2")
            .bind(self.company)
            .bind(key)
            .fetch_optional(&self.pool)
            .await
            .unwrap()
    }
    async fn count(&self, table: &str, clause: &str) -> i64 {
        // Both identifiers are constant test source strings, never user input.
        sqlx::query_scalar(&format!(
            "SELECT count(*) FROM {table} WHERE company_id=$1 {clause}"
        ))
        .bind(self.company)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }
    async fn receipt(&self, action: &str, code: &str) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM governance_events WHERE company_id=$1 AND action=$2 AND payload->'detail'->>'code'=$3")
            .bind(self.company).bind(action).bind(code).fetch_one(&self.pool).await.unwrap()
    }
    async fn budgets(&self, grant: Uuid) -> (i64, i64) {
        sqlx::query_as("SELECT remaining_calls,remaining_writes FROM company_world_call_grants WHERE company_id=$1 AND id=$2")
            .bind(self.company).bind(grant).fetch_one(&self.pool).await.unwrap()
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn human_device_write_requires_exact_one_shot_approval(pool: PgPool) {
    let _lock = ENV_LOCK.lock().await;
    let _environment = TransportEnvironment::new();
    let f = Fixture::new(pool).await;
    let call = json!({"name":"put!","args":["safe/key",1]});
    let called_before = f.count("company_world_events", "AND kind='called'").await;
    let (status, pending) = f.request(&f.caller_token, "calls", call.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{pending}");
    assert_eq!(pending["code"], "world_call_approval_required");
    assert_eq!(
        f.value("safe/key").await,
        None,
        "unapproved call never writes"
    );
    assert_eq!(
        f.count("company_world_events", "AND kind='called'").await,
        called_before,
        "unapproved call never commits a success event"
    );
    assert_eq!(
        f.receipt("world_call_refused", "world_call_approval_required")
            .await,
        1
    );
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
    // A changed value has a different exact identity and cannot consume that approval.
    let (status, different) = f
        .request(
            &f.caller_token,
            "calls",
            json!({"name":"put!","args":["safe/key",2]}),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{different}");
    f.ok(&f.caller_token, "calls", call).await;
    assert_eq!(f.value("safe/key").await, Some(json!(1)));
    let approval_status: String =
        sqlx::query_scalar("SELECT status FROM company_approval_requests WHERE id=$1")
            .bind(request_id)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert_eq!(approval_status, "consumed");
    assert_eq!(
        f.count(
            "governance_events",
            "AND action='tool_call_approval_consumed'"
        )
        .await,
        1
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn scoped_grant_dry_run_and_exhaustion_are_enforced_by_http(pool: PgPool) {
    let _lock = ENV_LOCK.lock().await;
    let _environment = TransportEnvironment::new();
    let f = Fixture::new(pool).await;
    let grant = f.grant("put!", 1, 1, 3600).await;
    f.ok(
        &f.agent_token,
        "calls",
        json!({"name":"put!","args":["safe/key",1],"dry_run":true}),
    )
    .await;
    assert_eq!(f.value("safe/key").await, None);
    assert_eq!(f.budgets(grant).await, (1, 1));
    let (status, outside) = f
        .request(
            &f.agent_token,
            "calls",
            json!({"name":"put!","args":["outside/key",1]}),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{outside}");
    assert_eq!(f.value("outside/key").await, None);
    assert_eq!(f.budgets(grant).await, (1, 1));
    f.ok(
        &f.agent_token,
        "calls",
        json!({"name":"put!","args":["safe/key",1]}),
    )
    .await;
    assert_eq!(f.budgets(grant).await, (0, 0));
    let (status, exhausted) = f
        .request(
            &f.agent_token,
            "calls",
            json!({"name":"put!","args":["safe/next",2]}),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{exhausted}");
    assert_eq!(f.value("safe/next").await, None);
    // Invalid issuance and missing revocation must leave durable refusal evidence.
    let (status, invalid) = f.request(&f.owner_token, "grants", json!({"agent_id":f.agent,"name":"put!","key_prefix":"safe/","ttl_seconds":0,"call_budget":1,"write_budget":1})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{invalid}");
    assert_eq!(
        f.receipt("world_call_grant_issue_refused", "invalid_world_grant")
            .await,
        1
    );
    let (status, missing) = f
        .request(
            &f.owner_token,
            &format!("grants/{}/revoke", Uuid::new_v4()),
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");
    assert_eq!(
        f.receipt("world_call_grant_revoke_refused", "world_grant_not_active")
            .await,
        1
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn expired_grant_and_newer_write_undo_refuse_without_effects(pool: PgPool) {
    let _lock = ENV_LOCK.lock().await;
    let _environment = TransportEnvironment::new();
    let f = Fixture::new(pool).await;
    let expired = f.grant("put!", 1, 1, 1).await;
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let (status, response) = f
        .request(
            &f.agent_token,
            "calls",
            json!({"name":"put!","args":["safe/key",1]}),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{response}");
    assert_eq!(f.budgets(expired).await, (1, 1));
    let grant = f.grant("put!", 2, 2, 3600).await;
    let first = f
        .ok(
            &f.agent_token,
            "calls",
            json!({"name":"put!","args":["safe/key",1]}),
        )
        .await;
    f.ok(
        &f.agent_token,
        "calls",
        json!({"name":"put!","args":["safe/key",2]}),
    )
    .await;
    let (status, conflict) = f
        .request(
            &f.owner_token,
            &format!("calls/{}/undo", first["event_id"].as_str().unwrap()),
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{conflict}");
    assert_eq!(f.value("safe/key").await, Some(json!(2)));
    assert_eq!(f.budgets(grant).await, (0, 0));
    assert_eq!(
        f.count("company_world_events", "AND kind='undone'").await,
        0
    );
    assert_eq!(
        f.receipt("world_undo_refused", "world_undo_conflict").await,
        1
    );
}

async fn capacity_undo_sequence(f: &Fixture, key: &str, replacement: Value) {
    f.grant("delete!", 1, 1, 3600).await;
    f.grant("put!", 1, 1, 3600).await;
    let deletion = f
        .ok(
            &f.agent_token,
            "calls",
            json!({"name":"delete!","args":[key]}),
        )
        .await;
    f.ok(
        &f.agent_token,
        "calls",
        json!({"name":"put!","args":["safe/replacement",replacement]}),
    )
    .await;
    let before = f.count("company_world_state", "").await;
    let (status, refused) = f
        .request(
            &f.owner_token,
            &format!("calls/{}/undo", deletion["event_id"].as_str().unwrap()),
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["code"], "world_state_full");
    assert_eq!(
        f.value(key).await,
        None,
        "failed undo rolls back restored state"
    );
    assert_eq!(f.count("company_world_state", "").await, before);
    assert_eq!(
        f.count("company_world_events", "AND kind='undone'").await,
        0,
        "failed undo rolls back success event"
    );
    assert_eq!(
        f.receipt("world_undo_refused", "world_state_full").await,
        1,
        "refusal survives rollback"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn undo_cannot_restore_a_10001st_key(pool: PgPool) {
    let _lock = ENV_LOCK.lock().await;
    let _environment = TransportEnvironment::new();
    let f = Fixture::new(pool).await;
    sqlx::query("INSERT INTO company_world_state(company_id,key,value,updated_by,updated_by_event_id) SELECT $1,'safe/k'||n,'0'::jsonb,'fixture',gen_random_uuid() FROM generate_series(1,10000) n")
        .bind(f.company).execute(&f.pool).await.unwrap();
    capacity_undo_sequence(&f, "safe/k1", json!(0)).await;
    assert_eq!(f.count("company_world_state", "").await, 10000);
}

#[sqlx::test(migrations = "./migrations")]
async fn undo_cannot_exceed_total_state_bytes(pool: PgPool) {
    let _lock = ENV_LOCK.lock().await;
    let _environment = TransportEnvironment::new();
    let f = Fixture::new(pool).await;
    sqlx::query("INSERT INTO company_world_state(company_id,key,value,updated_by,updated_by_event_id) SELECT $1,'safe/k'||n,to_jsonb(repeat('x',262000)),'fixture',gen_random_uuid() FROM generate_series(1,32) n")
        .bind(f.company).execute(&f.pool).await.unwrap();
    capacity_undo_sequence(&f, "safe/k1", json!("x".repeat(262000))).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn undo_restores_present_null_and_is_not_repeatable(pool: PgPool) {
    let _lock = ENV_LOCK.lock().await;
    let _environment = TransportEnvironment::new();
    let f = Fixture::new(pool).await;
    f.grant("put!", 2, 2, 3600).await;
    f.ok(
        &f.agent_token,
        "calls",
        json!({"name":"put!","args":["safe/key",null]}),
    )
    .await;
    let replacement = f
        .ok(
            &f.agent_token,
            "calls",
            json!({"name":"put!","args":["safe/key",1]}),
        )
        .await;
    let path = format!("calls/{}/undo", replacement["event_id"].as_str().unwrap());
    f.ok(&f.owner_token, &path, json!({})).await;
    assert_eq!(
        f.value("safe/key").await,
        Some(Value::Null),
        "undo restores JSON null rather than deleting its key"
    );
    let (status, repeat) = f.request(&f.owner_token, &path, json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{repeat}");
    assert_eq!(
        f.count("company_world_events", "AND kind='undone'").await,
        1
    );
    assert_eq!(
        f.receipt("world_undo_refused", "world_undo_conflict").await,
        1
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn public_history_and_receipts_hide_raw_undo_values(pool: PgPool) {
    let _lock = ENV_LOCK.lock().await;
    let _environment = TransportEnvironment::new();
    let f = Fixture::new(pool).await;
    let prior = "private-prior-value-for-undo";
    let after = "private-current-value-for-undo";
    f.grant("put!", 2, 2, 3600).await;
    f.ok(
        &f.agent_token,
        "calls",
        json!({"name":"put!","args":["safe/key",prior]}),
    )
    .await;
    let replacement = f
        .ok(
            &f.agent_token,
            "calls",
            json!({"name":"put!","args":["safe/key",after]}),
        )
        .await;
    let event_id = Uuid::parse_str(replacement["event_id"].as_str().unwrap()).unwrap();
    let stored: Value = sqlx::query_scalar(
        "SELECT payload FROM company_world_events WHERE company_id=$1 AND id=$2",
    )
    .bind(f.company)
    .bind(event_id)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(
        stored["write_history"][0]["before"], prior,
        "server retains exact prior value for undo"
    );
    assert_eq!(stored["write_history"][0]["after"], after);
    f.ok(&f.owner_token, &format!("calls/{event_id}/undo"), json!({}))
        .await;
    assert_eq!(
        f.value("safe/key").await,
        Some(json!(prior)),
        "redaction does not break undo"
    );
    for suffix in [
        "world/events?limit=100",
        "governance/events?action=world_state_written",
        "governance/events?action=world_call_undone",
    ] {
        let (status, response) = f
            .request_method(
                "GET",
                &f.agent_token,
                &format!("/api/company/companies/{}/{suffix}", f.company),
                Value::Null,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{suffix}: {response}");
        let events = response["events"].as_array().expect("public events array");
        assert!(
            !events.is_empty(),
            "{suffix} must exercise actual returned records"
        );
        for event in events {
            assert!(
                event["payload"].get("write_history").is_none(),
                "{suffix} leaked raw undo history: {event}"
            );
        }
        let public = response.to_string();
        assert!(
            !public.contains(prior) && !public.contains(after),
            "{suffix} leaked raw state values: {response}"
        );
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn accepted_snapshot_change_lapses_grant_but_pending_proposal_does_not(pool: PgPool) {
    let _lock = ENV_LOCK.lock().await;
    let _environment = TransportEnvironment::new();
    let f = Fixture::new(pool).await;
    let grant = f.grant("put!", 2, 2, 3600).await;
    let proposal = f
        .ok(
            &f.agent_token,
            "definitions",
            json!({
                "source":"(defn helper [x] (+ x 1))",
                "examples":[{"args":[1],"expect":2}]
            }),
        )
        .await;
    f.ok(
        &f.agent_token,
        "calls",
        json!({"name":"put!","args":["safe/before",1]}),
    )
    .await;
    assert_eq!(
        f.budgets(grant).await,
        (1, 1),
        "unaccepted proposal does not change grant snapshot"
    );
    let (_, reviewed) = f
        .request_method(
            "GET",
            &f.owner_token,
            &format!("/api/company/companies/{}/world", f.company),
            Value::Null,
        )
        .await;
    f.ok(
        &f.owner_token,
        &format!(
            "definitions/{}/decision",
            proposal["version"]["id"].as_str().unwrap()
        ),
        json!({"decision":"accept"}),
    )
    .await;
    let (stale_status, stale) = f.request(&f.owner_token, "grants", json!({"agent_id":f.agent,"name":"put!","key_prefix":"safe/","ttl_seconds":3600,"call_budget":1,"write_budget":1,"expected_snapshot":reviewed["snapshot"]})).await;
    assert_eq!(stale_status, StatusCode::CONFLICT, "{stale}");
    assert_eq!(stale["code"], "world_grant_review_stale");
    let (status, refused) = f
        .request(
            &f.agent_token,
            "calls",
            json!({"name":"put!","args":["safe/after",2]}),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["code"], "world_call_approval_required");
    assert_eq!(f.value("safe/after").await, None);
    assert_eq!(
        f.budgets(grant).await,
        (1, 1),
        "changed accepted world cannot consume old grant"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn issuer_device_revocation_lapses_grant_and_keeps_one_shot_fallback(pool: PgPool) {
    let _lock = ENV_LOCK.lock().await;
    let _environment = TransportEnvironment::new();
    let f = Fixture::new(pool).await;
    let grant = f.grant("put!", 1, 1, 3600).await;
    // Model an external device lifecycle change through its actual database state.
    // Agent authority remains active; only this grant's human issuer loses authority.
    sqlx::query("UPDATE company_device_authorizations SET status='revoked',revoked_at=clock_timestamp(),revocation_reason='world policy test' WHERE company_id=$1 AND id=(SELECT device_authorization_id FROM company_principal_tokens WHERE company_id=$1 AND token_hash=$2)")
        .bind(f.company).bind(hash_principal_token(&f.owner_token)).execute(&f.pool).await.unwrap();
    let fallback_owner = seed_human(&f.pool, f.company, "independent-owner", "owner").await;
    let call = json!({"name":"put!","args":["safe/key",1]});
    let (status, pending) = f.request(&f.agent_token, "calls", call.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{pending}");
    assert_eq!(pending["code"], "world_call_approval_required");
    assert_eq!(f.value("safe/key").await, None);
    assert_eq!(
        f.budgets(grant).await,
        (1, 1),
        "revoked issuer cannot spend grant"
    );
    let request = Uuid::parse_str(pending["approval_request_id"].as_str().unwrap()).unwrap();
    let key: String =
        sqlx::query_scalar("SELECT subject_id FROM company_approval_requests WHERE id=$1")
            .bind(request)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    let (status, approved) = f
        .request_path(
            &fallback_owner,
            &format!(
                "/api/company/companies/{}/tool-call-approvals/decision",
                f.company
            ),
            json!({"approval_key":key,"decision":"approve"}),
        )
        .await;
    assert!(status.is_success(), "{status}: {approved}");
    f.ok(&f.agent_token, "calls", call).await;
    assert_eq!(f.value("safe/key").await, Some(json!(1)));
    assert_eq!(
        f.budgets(grant).await,
        (1, 1),
        "one-shot fallback leaves lapsed grant untouched"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn undo_of_a_new_key_restores_absence(pool: PgPool) {
    let _lock = ENV_LOCK.lock().await;
    let _environment = TransportEnvironment::new();
    let f = Fixture::new(pool).await;
    assert_eq!(f.value("safe/new-key").await, None);
    f.grant("put!", 1, 1, 3600).await;
    let created = f
        .ok(
            &f.agent_token,
            "calls",
            json!({"name":"put!","args":["safe/new-key",null]}),
        )
        .await;
    assert_eq!(f.value("safe/new-key").await, Some(Value::Null));
    f.ok(
        &f.owner_token,
        &format!("calls/{}/undo", created["event_id"].as_str().unwrap()),
        json!({}),
    )
    .await;
    assert_eq!(
        f.value("safe/new-key").await,
        None,
        "undo removes newly created null key rather than retaining JSON null"
    );
    assert_eq!(
        f.count("company_world_events", "AND kind='undone'").await,
        1
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn human_world_inbox_exposes_exact_key_without_private_history(pool: PgPool) {
    let _lock = ENV_LOCK.lock().await;
    let _environment = TransportEnvironment::new();
    let f = Fixture::new(pool).await;
    let (status, pending) = f
        .request(
            &f.agent_token,
            "calls",
            json!({"name":"put!","args":["safe/inbox",1]}),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{pending}");
    let path = format!("/api/company/companies/{}/world/approvals", f.company);
    let (status, inbox) = f
        .request_method("GET", &f.owner_token, &path, Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK, "{inbox}");
    let entry = &inbox["requests"][0];
    assert_eq!(entry["id"], pending["approval_request_id"]);
    assert_eq!(entry["world_call"]["write_keys"], json!(["safe/inbox"]));
    assert_eq!(entry["world_call"]["args"], json!(["safe/inbox", 1]));
    assert!(!inbox.to_string().contains("write_history"));
    let key = entry["approval_key"]
        .as_str()
        .expect("authoritative approval key");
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
    f.ok(
        &f.agent_token,
        "calls",
        json!({"name":"put!","args":["safe/inbox",1]}),
    )
    .await;
    let (status, inbox) = f
        .request_method("GET", &f.owner_token, &path, Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK, "{inbox}");
    assert_eq!(inbox["requests"], json!([]));
    let (status, refused) = f
        .request_method("GET", &f.agent_token, &path, Value::Null)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
}

#[path = "world_grants_http/pi_runtime.rs"]
mod pi_runtime;

#[path = "world_grants_http/grant_issuer.rs"]
mod grant_issuer;

#[path = "world_grants_http/pi_admission.rs"]
mod pi_admission;

#[cfg(feature = "beads-bridge")]
#[path = "world_grants_http/world_repairs.rs"]
mod world_repairs;
