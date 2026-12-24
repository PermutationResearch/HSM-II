//! Beads outbox worker enrollment (hsm-r1bi).
//!
//! Drives the served `console_router` against a migrated database: the
//! executor credential gate, the device-signed human approval, the enrollment
//! routines, the outbox executor lane, and the mutation guard are the real
//! gates. The worker identity must work on the outbox executor lane and
//! nowhere else.

use axum::{
    body::Body,
    http::{Request, StatusCode},
    Router,
};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use ed25519_dalek::{Signer, SigningKey};
use hyper_stigmergy::console::{console_router, ConsoleState};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

const TRANSPORT_TOKEN: &str = "beads-outbox-worker-enrollment-transport-token";
const EXECUTOR_TOKEN: &str = "beads-outbox-worker-enrollment-executor-token";

struct Human {
    company_id: Uuid,
    membership_id: Uuid,
    device_id: Uuid,
    signing_key: SigningKey,
}

fn app(pool: &PgPool) -> Router {
    std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", TRANSPORT_TOKEN);
    console_router(ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-beads-outbox-worker-enrollment"),
        Some(pool.clone()),
    ))
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

async fn seed(pool: &PgPool, slug: &str, role: &str) -> Human {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .expect("company");
    let owner_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'owner','owner','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("owner agent");
    let human_id: Uuid = sqlx::query_scalar(
        "INSERT INTO human_identities(display_name) VALUES('Enrolling Human') RETURNING id",
    )
    .fetch_one(pool)
    .await
    .expect("human");
    let membership_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_human_memberships
           (company_id,human_identity_id,role,approved_by_principal_kind,approved_by_principal_id)
           VALUES($1,$2,$3,'company_agent',$4) RETURNING id"#,
    )
    .bind(company_id)
    .bind(human_id)
    .bind(role)
    .bind(owner_id)
    .fetch_one(pool)
    .await
    .expect("membership");
    let signing_key = SigningKey::from_bytes(&[33; 32]);
    let public_key = signing_key.verifying_key().to_bytes();
    let device_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO human_devices(human_identity_id,display_name,public_key_base64,key_thumbprint)
           VALUES($1,'Operator Mac',$2,$3) RETURNING id"#,
    )
    .bind(human_id)
    .bind(BASE64.encode(public_key))
    .bind(sha256_hex(&public_key))
    .fetch_one(pool)
    .await
    .expect("device");
    sqlx::query(
        r#"INSERT INTO company_device_authorizations
           (company_id,membership_id,device_id,approved_by_principal_kind,approved_by_principal_id,approval_source)
           VALUES($1,$2,$3,'company_agent',$4,'owner_approval')"#,
    )
    .bind(company_id)
    .bind(membership_id)
    .bind(device_id)
    .bind(owner_id)
    .execute(pool)
    .await
    .expect("device authorization");
    Human {
        company_id,
        membership_id,
        device_id,
        signing_key,
    }
}

/// A device-signed request whose proof covers `proof_body` (empty for GET).
fn device_request(
    human: &Human,
    method: &str,
    suffix: &str,
    body: Option<Value>,
    proof_body: &str,
) -> Request<Body> {
    let path = format!(
        "/api/company/companies/{}/human-access/{suffix}",
        human.company_id
    );
    let timestamp = chrono::Utc::now().timestamp();
    let nonce = Uuid::new_v4();
    let canonical = format!(
        "hsm.company_os.device_request.v1\n{}\n{timestamp}\n{nonce}\n{method}\n{path}\n{}",
        human.device_id,
        sha256_hex(proof_body.as_bytes())
    );
    let signature = human.signing_key.sign(canonical.as_bytes());
    let builder = Request::builder()
        .method(method)
        .uri(&path)
        .header("authorization", format!("Bearer {TRANSPORT_TOKEN}"))
        .header("x-hsm-device-id", human.device_id.to_string())
        .header("x-hsm-device-timestamp", timestamp.to_string())
        .header("x-hsm-device-nonce", nonce.to_string())
        .header(
            "x-hsm-device-signature",
            BASE64.encode(signature.to_bytes()),
        );
    match body {
        Some(body) => builder
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    }
}

fn approve_proof(enrollment_id: &str, user_code: &str) -> String {
    let fields = [enrollment_id, user_code];
    let mut canonical = String::from("hsm.company_os.outbox_worker_approve.v1");
    for field in fields {
        canonical.push('\n');
        canonical.push_str(&format!("{}:{field}", field.len()));
    }
    canonical
}

fn approve(human: &Human, enrollment_id: &str, user_code: &str) -> Request<Body> {
    device_request(
        human,
        "POST",
        "outbox-worker-enrollments/approve",
        Some(json!({"enrollment_id": enrollment_id, "user_code": user_code})),
        &approve_proof(enrollment_id, user_code),
    )
}

/// An outbox executor-lane request. `executor` toggles the host credential and
/// `principal` the worker's access token.
fn executor(
    company_id: Uuid,
    method: &str,
    suffix: &str,
    body: Option<Value>,
    executor: bool,
    principal: Option<&str>,
) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(format!(
            "/api/company/companies/{company_id}/beads/outbox{suffix}"
        ))
        .header("authorization", format!("Bearer {TRANSPORT_TOKEN}"));
    if executor {
        builder = builder.header("x-hsm-beads-outbox-executor", EXECUTOR_TOKEN);
    }
    if let Some(principal) = principal {
        builder = builder
            .header("x-hsm-principal-token", principal)
            .header("x-hsm-principal-company-id", company_id.to_string());
    }
    match body {
        Some(body) => builder
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    }
}

/// A guarded mutation the worker has no business making.
fn admit_run(company_id: Uuid, principal_token: &str) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(format!("/api/company/companies/{company_id}/agent-runs"))
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {TRANSPORT_TOKEN}"))
        .header("x-hsm-principal-token", principal_token)
        .header("x-hsm-principal-company-id", company_id.to_string())
        .body(Body::from(
            json!({
                "external_run_id": format!("outbox-worker:{}", Uuid::new_v4()),
                "external_system": "beads-outbox-worker",
            })
            .to_string(),
        ))
        .unwrap()
}

/// A worker mutation outside the outbox, with or without the host credential.
fn lane_post(
    company_id: Uuid,
    path: &str,
    body: &Value,
    executor: bool,
    principal: &str,
) -> Request<Body> {
    let mut builder = Request::builder()
        .method("POST")
        .uri(format!("/api/company/companies/{company_id}/{path}"))
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {TRANSPORT_TOKEN}"))
        .header("x-hsm-principal-token", principal)
        .header("x-hsm-principal-company-id", company_id.to_string());
    if executor {
        builder = builder.header("x-hsm-beads-outbox-executor", EXECUTOR_TOKEN);
    }
    builder.body(Body::from(body.to_string())).unwrap()
}

async fn send(app: &Router, request: Request<Body>) -> (StatusCode, Value) {
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 256 * 1024)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

// The executor credential is process-wide configuration, so every assertion
// that needs it lives in this one test.
#[sqlx::test(migrations = "./migrations")]
async fn an_approved_worker_works_on_the_outbox_lane_and_nowhere_else(pool: PgPool) {
    let human = seed(&pool, "outbox-worker-enrollment", "owner").await;
    std::env::set_var("HSM_BEADS_OUTBOX_EXECUTOR_TOKEN", EXECUTOR_TOKEN);
    std::env::set_var(
        "HSM_BEADS_OUTBOX_EXECUTOR_COMPANY_ID",
        human.company_id.to_string(),
    );
    let app = app(&pool);
    let company = human.company_id;

    // Only the host executor credential opens a request.
    let (status, refused) = send(
        &app,
        executor(
            company,
            "POST",
            "/enrollment/request",
            Some(json!({"host_label": "ops-mac"})),
            false,
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{refused}");
    let (status, opened) = send(
        &app,
        executor(
            company,
            "POST",
            "/enrollment/request",
            Some(json!({"host_label": "ops-mac"})),
            true,
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{opened}");
    let device_code = opened["device_code"]
        .as_str()
        .expect("device_code")
        .to_string();
    let user_code = opened["user_code"].as_str().expect("user_code").to_string();
    let enrollment_id = opened["enrollment_id"]
        .as_str()
        .expect("enrollment_id")
        .to_string();

    let (status, pending) = send(
        &app,
        executor(
            company,
            "POST",
            "/enrollment/redeem",
            Some(json!({"device_code": device_code})),
            true,
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{pending}");
    assert_eq!(pending["status"], "pending");

    // The owner sees the request and approves the printed code.
    let (status, listed) = send(
        &app,
        device_request(&human, "GET", "outbox-worker-enrollments", None, ""),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(listed["pending"][0]["user_code"], user_code.as_str());
    assert_eq!(listed["pending"][0]["host_label"], "ops-mac");
    assert!(listed["worker"].is_null());
    let (status, mismatch) = send(&app, approve(&human, &enrollment_id, "ZZZZ-ZZZZ")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{mismatch}");
    // Like CLI grants, the device proof covers the normalized code.
    let (status, approved) = send(&app, approve(&human, &enrollment_id, &user_code)).await;
    assert_eq!(status, StatusCode::OK, "{approved}");
    assert_eq!(
        approved["approved_by"],
        format!("human-membership:{}", human.membership_id)
    );
    let principal = approved["principal"]
        .as_str()
        .expect("principal")
        .to_string();
    assert!(principal.starts_with("beads-outbox-worker-"), "{principal}");

    // Redeemed once.
    let (status, issued) = send(
        &app,
        executor(
            company,
            "POST",
            "/enrollment/redeem",
            Some(json!({"device_code": device_code})),
            true,
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{issued}");
    assert_eq!(issued["principal"], principal.as_str());
    let access = issued["access_token"].as_str().expect("access").to_string();
    let refresh = issued["refresh_token"]
        .as_str()
        .expect("refresh")
        .to_string();
    let (status, again) = send(
        &app,
        executor(
            company,
            "POST",
            "/enrollment/redeem",
            Some(json!({"device_code": device_code})),
            true,
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::GONE, "{again}");

    // The executor lane accepts the worker.
    let (status, beat) = send(
        &app,
        executor(
            company,
            "POST",
            "/heartbeat",
            Some(json!({"instance_id": "worker-1"})),
            true,
            Some(&access),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "heartbeat: {beat}");
    assert_eq!(beat["executor"], principal.as_str());
    let (status, queue) = send(
        &app,
        executor(
            company,
            "GET",
            "?status=prepared",
            None,
            true,
            Some(&access),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "queue read: {queue}");

    // Without the executor credential, or outside the outbox, it is refused.
    let (status, bare) = send(
        &app,
        executor(
            company,
            "GET",
            "?status=prepared",
            None,
            false,
            Some(&access),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "token alone must not read the queue: {bare}"
    );
    let (status, run) = send(&app, admit_run(company, &access)).await;
    assert!(
        status == StatusCode::FORBIDDEN || status == StatusCode::UNAUTHORIZED,
        "the worker holds no delegation and must not admit a run: {status} {run}"
    );

    // Three projection routes accept it through the real mutation guard, though
    // it holds no delegation. The executor credential is still required, and an
    // ordinary task write stays refused even on the executor lane.
    let revision = format!(
        "beads-snapshot-sha256:{};epoch-sha256:{}",
        "a".repeat(64),
        "b".repeat(64)
    );
    let apply = json!({
        "reconciliation_id": Uuid::new_v4(),
        "source_revision": revision,
        "beads": [{
            "bead_id": "hsm-closed", "status": "closed", "ready": false,
            "updated_at": "2026-01-01T00:00:00Z", "title": "closed", "specification": "",
            "priority": 0, "capability_refs": [],
        }],
    });
    let started = json!({
        "reconciliation_id": Uuid::new_v4(), "event_type": "started", "summary": {"trigger": "test"},
    });
    for (path, body, on_lane) in [
        ("beads/projection/apply", &apply, StatusCode::OK),
        (
            "flywheel/projection-reconciliation-events",
            &started,
            StatusCode::CREATED,
        ),
    ] {
        let (status, got) = send(&app, lane_post(company, path, body, true, &access)).await;
        assert_eq!(status, on_lane, "{path}: {got}");
        let (status, got) = send(&app, lane_post(company, path, body, false, &access)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path} off the lane: {got}");
        assert_eq!(got["code"], "delegation_required");
    }
    // Admitted by the guard, then judged on its own contents by the handler.
    let (status, evidence) = send(
        &app,
        lane_post(company, "flywheel/bead-evidence", &json!({}), true, &access),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{evidence}");
    let task = json!({"title": "ordinary work"});
    let (status, refused) = send(&app, lane_post(company, "tasks", &task, true, &access)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["code"], "delegation_required");

    // The refresh token is not a bearer, rotates once, and the old pair dies.
    let (status, as_bearer) = send(
        &app,
        executor(
            company,
            "POST",
            "/heartbeat",
            Some(json!({"instance_id": "worker-1"})),
            true,
            Some(&refresh),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "refresh used as bearer: {as_bearer}"
    );
    let (status, rotated) = send(
        &app,
        executor(
            company,
            "POST",
            "/enrollment/refresh",
            Some(json!({"refresh_token": refresh})),
            true,
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{rotated}");
    assert_eq!(
        rotated["refresh_expires_at"], issued["refresh_expires_at"],
        "refresh expiry is fixed"
    );
    let (status, reused) = send(
        &app,
        executor(
            company,
            "POST",
            "/enrollment/refresh",
            Some(json!({"refresh_token": refresh})),
            true,
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{reused}");
    assert_eq!(reused["code"], "enrollment_required");
    let (status, old) = send(
        &app,
        executor(
            company,
            "POST",
            "/heartbeat",
            Some(json!({"instance_id": "worker-1"})),
            true,
            Some(&access),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "replaced access token still works: {old}"
    );

    // Deactivating the worker revokes the enrollment.
    sqlx::query("UPDATE company_agents SET status='inactive' WHERE company_id=$1 AND name=$2")
        .bind(company)
        .bind(&principal)
        .execute(&pool)
        .await
        .unwrap();
    let next_refresh = rotated["refresh_token"].as_str().expect("rotated refresh");
    let (status, revoked) = send(
        &app,
        executor(
            company,
            "POST",
            "/enrollment/refresh",
            Some(json!({"refresh_token": next_refresh})),
            true,
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{revoked}");
    assert_eq!(revoked["code"], "enrollment_required");

    // Receipts never carry a credential.
    let receipts: Vec<String> = sqlx::query_scalar(
        "SELECT payload::text FROM governance_events WHERE company_id=$1 AND action LIKE 'beads_outbox_worker_%'",
    )
    .bind(company)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(receipts.len(), 3, "requested, approved, enrolled");
    for receipt in &receipts {
        for secret in [&device_code, &access, &refresh] {
            assert!(
                !receipt.contains(secret.as_str()),
                "receipt leaked a credential"
            );
        }
    }
}

/// A pool whose every connection has assumed the runtime role, i.e. what the
/// served `hsm_console` actually runs as. The `sqlx::test` pool is a
/// superuser, which hides missing grants.
async fn runtime_role_pool(pool: &PgPool) -> PgPool {
    use sqlx::Executor as _;
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(4)
        .after_connect(|conn, _| {
            Box::pin(async move {
                conn.execute("SET ROLE hsm_company_runtime").await?;
                Ok(())
            })
        })
        .connect_with((*pool.connect_options()).clone())
        .await
        .expect("runtime-role pool")
}

#[sqlx::test(migrations = "./migrations")]
async fn an_owner_lists_and_approves_enrollments_as_the_runtime_role(pool: PgPool) {
    let human = seed(&pool, "outbox-worker-enrollment-runtime-role", "owner").await;
    let enrollment_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_outbox_worker_enrollments(company_id,user_code,poll_secret_hash,host_label,expires_at)
           VALUES($1,'ABCD-EFGH',$2,'ops-mac',now()+interval '10 minutes') RETURNING id"#,
    )
    .bind(human.company_id)
    .bind(sha256_hex(b"runtime-role-poll"))
    .fetch_one(&pool)
    .await
    .expect("enrollment");
    let app = app(&runtime_role_pool(&pool).await);

    let (status, listed) = send(
        &app,
        device_request(&human, "GET", "outbox-worker-enrollments", None, ""),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the runtime role must be able to list enrollments: {listed}"
    );
    assert_eq!(listed["pending"][0]["user_code"], "ABCD-EFGH");
    let (status, approved) = send(
        &app,
        approve(&human, &enrollment_id.to_string(), "ABCD-EFGH"),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the runtime role must be able to approve an enrollment: {approved}"
    );
    assert_eq!(
        approved["approved_by"],
        format!("human-membership:{}", human.membership_id)
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_member_can_neither_list_nor_approve_enrollments(pool: PgPool) {
    let human = seed(&pool, "outbox-worker-enrollment-member", "member").await;
    let app = app(&pool);
    let enrollment_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_outbox_worker_enrollments(company_id,user_code,poll_secret_hash,host_label,expires_at)
           VALUES($1,'ABCD-EFGH',$2,'ops-mac',now()+interval '10 minutes') RETURNING id"#,
    )
    .bind(human.company_id)
    .bind(sha256_hex(b"member-poll"))
    .fetch_one(&pool)
    .await
    .expect("enrollment");

    let (status, listed) = send(
        &app,
        device_request(&human, "GET", "outbox-worker-enrollments", None, ""),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{listed}");
    assert_eq!(listed["code"], "not_owner_admin");
    let (status, approved) = send(
        &app,
        approve(&human, &enrollment_id.to_string(), "ABCD-EFGH"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{approved}");
    let workers: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_agents WHERE company_id=$1 AND adapter_type='beads-outbox-worker'",
    )
    .bind(human.company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(workers, 0);
}
