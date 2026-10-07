//! The Console CRM, driven the way the Console drives it: as a person.
//!
//! The Console proxy authenticates people with the `human_membership` principal
//! minted by `human-access/principal-exchange`, so every route the CRM page
//! calls must accept that principal for an owner or admin. Members and viewers
//! read customers and requests but not deals or account activity, and never
//! change company state. These tests serve the real `console_router` against a
//! migrated database.

use axum::{
    body::Body,
    http::{Request, StatusCode},
    Router,
};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use ed25519_dalek::{Signer, SigningKey};
use hyper_stigmergy::console::{console_router, ConsoleState};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

const TRANSPORT_TOKEN: &str = "human-crm-access-transport-token";

struct Human {
    company_id: Uuid,
    membership_id: Uuid,
    device_id: Uuid,
    signing_key: SigningKey,
}

fn app(pool: &PgPool) -> Router {
    // Every test in this binary uses the same value, so concurrent tests agree.
    std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", TRANSPORT_TOKEN);
    console_router(ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-human-crm-access"),
        Some(pool.clone()),
    ))
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// One company with an owner agent and one person whose device is authorized
/// for the company with the given membership role.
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
        "INSERT INTO human_identities(display_name) VALUES('CRM Human') RETURNING id",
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
    // One key per seeded person: several people can share a test database.
    let key_seed: [u8; 32] = Sha256::digest(slug.as_bytes())
        .as_slice()
        .try_into()
        .expect("32-byte key seed");
    let signing_key = SigningKey::from_bytes(&key_seed);
    let public_key = signing_key.verifying_key().to_bytes();
    let device_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO human_devices(human_identity_id,display_name,public_key_base64,key_thumbprint)
           VALUES($1,'CRM Mac',$2,$3) RETURNING id"#,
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

/// A device-signed, empty-body POST to one of the company's `human-access`
/// routes, exactly as the Console broker and the capture CLI sign it.
async fn device_post(app: &Router, human: &Human, route: &str) -> (StatusCode, Value) {
    let path = format!(
        "/api/company/companies/{}/human-access/{route}",
        human.company_id
    );
    let timestamp = chrono::Utc::now().timestamp();
    let nonce = Uuid::new_v4();
    let canonical = format!(
        "hsm.company_os.device_request.v1\n{}\n{timestamp}\n{nonce}\nPOST\n{path}\n{}",
        human.device_id,
        sha256_hex(b"")
    );
    let signature = human.signing_key.sign(canonical.as_bytes());
    let request = Request::builder()
        .method("POST")
        .uri(&path)
        .header("authorization", format!("Bearer {TRANSPORT_TOKEN}"))
        .header("x-hsm-device-id", human.device_id.to_string())
        .header("x-hsm-device-timestamp", timestamp.to_string())
        .header("x-hsm-device-nonce", nonce.to_string())
        .header(
            "x-hsm-device-signature",
            BASE64.encode(signature.to_bytes()),
        )
        .body(Body::empty())
        .unwrap();
    send(app, request).await
}

/// The person's company principal, minted exactly as the Console proxy mints it.
async fn human_principal(app: &Router, human: &Human) -> String {
    let (status, body) = device_post(app, human, "principal-exchange").await;
    assert_eq!(status, StatusCode::OK, "principal exchange refused: {body}");
    body["credential"].as_str().expect("credential").to_owned()
}

fn crm_request(
    human: &Human,
    token: &str,
    method: &str,
    route: &str,
    body: Option<Value>,
) -> Request<Body> {
    let builder = Request::builder()
        .method(method)
        .uri(format!(
            "/api/company/companies/{}{route}",
            human.company_id
        ))
        .header("authorization", format!("Bearer {TRANSPORT_TOKEN}"))
        .header("x-hsm-principal-token", token)
        .header("x-hsm-principal-company-id", human.company_id.to_string());
    match body {
        Some(body) => builder
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    }
}

async fn send(app: &Router, request: Request<Body>) -> (StatusCode, Value) {
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// Every read the CRM page makes on load.
const CRM_READS: &[&str] = &[
    "/customers?limit=200",
    "/external-records?kind=deal&limit=200",
    "/intelligence/business-data/entities/orders",
    "/intelligence/business-data/entities/invoices",
    "/intelligence/business-data/entities/tickets",
    "/customer-requests?limit=500",
];

async fn refused_crm_reads(app: &Router, human: &Human, token: &str) -> Vec<String> {
    let mut refused = Vec::new();
    for route in CRM_READS {
        let (status, body) = send(app, crm_request(human, token, "GET", route, None)).await;
        if !status.is_success() {
            refused.push(format!("GET {route} -> {status} {body}"));
        }
    }
    refused
}

#[sqlx::test(migrations = "./migrations")]
async fn an_owner_or_admin_can_load_the_crm(pool: PgPool) {
    for role in ["owner", "admin"] {
        let human = seed(&pool, &format!("crm-person-reads-{role}"), role).await;
        let app = app(&pool);
        let token = human_principal(&app, &human).await;

        let refused = refused_crm_reads(&app, &human, &token).await;
        assert!(
            refused.is_empty(),
            "the CRM page must load for an {role}:\n{}",
            refused.join("\n")
        );
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_member_or_viewer_reads_accounts_but_not_deals_or_activity(pool: PgPool) {
    for role in ["member", "viewer"] {
        let human = seed(&pool, &format!("crm-person-narrow-{role}"), role).await;
        let app = app(&pool);
        let token = human_principal(&app, &human).await;

        for route in ["/customers?limit=200", "/customer-requests?limit=500"] {
            let (status, body) = send(&app, crm_request(&human, &token, "GET", route, None)).await;
            assert!(
                status.is_success(),
                "a {role} still reads GET {route}: {status} {body}"
            );
        }
        for route in [
            "/external-records?kind=deal&limit=200",
            "/intelligence/business-data/entities/orders",
            "/intelligence/business-data/entities/invoices",
            "/intelligence/business-data/entities/tickets",
        ] {
            let (status, body) = send(&app, crm_request(&human, &token, "GET", route, None)).await;
            assert_eq!(
                status,
                StatusCode::FORBIDDEN,
                "GET {route} is for owners and admins, not a {role}: {body}"
            );
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_person_reads_only_what_the_crm_shows(pool: PgPool) {
    // Even an owner's Console session stays out of the agent-only reads.
    let human = seed(&pool, "crm-person-boundary", "owner").await;
    let app = app(&pool);
    let token = human_principal(&app, &human).await;

    // The CRM opening stays narrow: other record kinds, an unfiltered listing,
    // and other entity lists remain agent-only reads.
    for route in [
        "/external-records?kind=obligation&limit=200",
        "/external-records?kind=invoice&limit=200",
        "/external-records?limit=200",
        "/intelligence/business-data/entities/products",
        "/intelligence/business-data/entities/suppliers",
    ] {
        let (status, body) = send(&app, crm_request(&human, &token, "GET", route, None)).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "GET {route} must stay agent-only: {body}"
        );
    }
}

/// The rows `company_find_active_principal_token` returns for a credential:
/// `(company_id, principal, principal_kind)`. Mutation admission requires
/// exactly one.
async fn discovered(pool: &PgPool, credential: &str) -> Vec<(Uuid, String, String)> {
    sqlx::query_as(
        "SELECT company_id,principal,principal_kind FROM company_find_active_principal_token($1)",
    )
    .bind(sha256_hex(credential.trim().as_bytes()))
    .fetch_all(pool)
    .await
    .expect("principal discovery")
}

#[sqlx::test(migrations = "./migrations")]
async fn an_exchanged_console_credential_is_exactly_one_findable_principal(pool: PgPool) {
    let human = seed(&pool, "crm-exchange-discovery", "owner").await;
    let app = app(&pool);
    let first = human_principal(&app, &human).await;
    let second = human_principal(&app, &human).await;
    assert_ne!(first, second, "every exchange mints a fresh credential");

    let expected = vec![(
        human.company_id,
        format!("human-membership:{}", human.membership_id),
        "human_membership".to_owned(),
    )];
    // Each exchange stores one active, device-bound row under a unique hash,
    // so two live sessions for one membership never make either ambiguous.
    for credential in [&first, &second] {
        let stored: (i64, String, bool) = sqlx::query_as(
            r#"SELECT count(*), min(status), bool_and(device_authorization_id IS NOT NULL AND expires_at IS NOT NULL)
                 FROM company_principal_tokens WHERE token_hash=$1"#,
        )
        .bind(sha256_hex(credential.as_bytes()))
        .fetch_one(&pool)
        .await
        .expect("stored credential");
        assert_eq!(
            stored,
            (1, "active".to_owned(), true),
            "one active device-bound row"
        );
        assert_eq!(
            discovered(&pool, credential).await,
            expected,
            "mutation admission must discover the person's credential exactly once"
        );
    }

    // A credential outlives nothing that authentication would refuse: a
    // membership authorization change or a revoked device drops it.
    sqlx::query("UPDATE company_human_memberships SET authorization_version=authorization_version+1 WHERE id=$1")
        .bind(human.membership_id)
        .execute(&pool)
        .await
        .expect("bump authorization version");
    assert!(
        discovered(&pool, &first).await.is_empty(),
        "a stale authorization version is not discoverable"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn an_owner_creates_and_edits_crm_accounts_and_deals(pool: PgPool) {
    let human = seed(&pool, "crm-owner-writes", "owner").await;
    let app = app(&pool);
    let token = human_principal(&app, &human).await;

    let account = serde_json::json!({
        "external_ref": "crm:acme",
        "name": "Acme Inc.",
        "email": "ops@acme.example",
        "status": "prospect",
    });
    let (status, body) = send(
        &app,
        crm_request(&human, &token, "POST", "/customers", Some(account)),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "an owner creates an account: {body}"
    );
    let customer_id = body["customer"]["id"]
        .as_str()
        .expect("customer id")
        .to_owned();

    let edit = serde_json::json!({
        "external_ref": "crm:acme",
        "name": "Acme Incorporated",
        "email": "ops@acme.example",
        "status": "active",
    });
    let (status, body) = send(
        &app,
        crm_request(&human, &token, "POST", "/customers", Some(edit)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "an owner edits the account: {body}");
    assert_eq!(
        body["customer"]["id"],
        customer_id.as_str(),
        "the edit updates the same account"
    );
    assert_eq!(body["customer"]["name"], "Acme Incorporated");

    let deal = serde_json::json!({
        "source_system": "crm",
        "source_version": 1,
        "payload": {"title": "Acme renewal", "status": "open", "counterparty": "Acme Incorporated"},
    });
    let (status, body) = send(
        &app,
        crm_request(
            &human,
            &token,
            "PUT",
            "/external-records/deal/crm-acme-renewal",
            Some(deal),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "an owner records a deal: {body}"
    );

    let receipts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM governance_events WHERE company_id=$1 AND actor=$2 AND action='customer_upserted'",
    )
    .bind(human.company_id)
    .bind(format!("human-membership:{}", human.membership_id))
    .fetch_one(&pool)
    .await
    .expect("account receipts");
    assert_eq!(receipts, 2, "each account write is receipted to the person");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_member_cannot_change_company_state_even_without_delegation_enforcement(pool: PgPool) {
    let human = seed(&pool, "crm-member-writes", "member").await;
    // With enforcement off the delegation gate admits any principal, so only
    // the Console role check stands between a member and a write.
    sqlx::query(
        r#"UPDATE companies
              SET metadata=jsonb_set(COALESCE(metadata,'{}'::jsonb),'{work_package_policy}',
                                     '{"enforce_delegation":"false"}'::jsonb)
            WHERE id=$1"#,
    )
    .bind(human.company_id)
    .execute(&pool)
    .await
    .expect("disable delegation enforcement");
    let app = app(&pool);
    let token = human_principal(&app, &human).await;

    let (status, body) = send(
        &app,
        crm_request(
            &human,
            &token,
            "POST",
            "/customers",
            Some(serde_json::json!({"name": "Member Co."})),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "a member does not create accounts: {body}"
    );
    assert_eq!(body["code"], "human_owner_or_admin_required", "{body}");

    let created: i64 =
        sqlx::query_scalar("SELECT count(*) FROM company_customers WHERE company_id=$1")
            .bind(human.company_id)
            .fetch_one(&pool)
            .await
            .expect("customers");
    assert_eq!(created, 0, "the refused write left no account");
    let receipts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM governance_events WHERE company_id=$1 AND actor=$2 AND action='company_mutation_refused'",
    )
    .bind(human.company_id)
    .bind(format!("human-membership:{}", human.membership_id))
    .fetch_one(&pool)
    .await
    .expect("refusal receipts");
    assert_eq!(receipts, 1, "the refusal is receipted");
}

/// One capture suggestion, shaped like `services/crm-email-capture` writes it.
fn capture_suggestion(version: i64) -> Value {
    serde_json::json!({
        "source_system": "email-capture",
        "source_version": version,
        "payload": {"title": "Lead Co.", "status": "captured", "stage": "lead"},
    })
}

#[sqlx::test(migrations = "./migrations")]
async fn an_owner_device_enrolls_crm_capture_without_any_token_handling(pool: PgPool) {
    let human = seed(&pool, "crm-capture-enroll", "owner").await;
    let app = app(&pool);

    let (status, first) = device_post(&app, &human, "crm-capture-agent-exchange").await;
    assert_eq!(
        status,
        StatusCode::OK,
        "an owner's device enrolls capture: {first}"
    );
    let principal = first["principal"].as_str().expect("principal").to_owned();
    assert!(
        principal.starts_with("crm-email-capture-"),
        "capture has its own worker: {principal}"
    );
    assert_eq!(first["scopes"], serde_json::json!(["company_os:tasks"]));
    let token = first["credential"].as_str().expect("credential").to_owned();

    let (status, body) = send(
        &app,
        crm_request(
            &human,
            &token,
            "GET",
            "/external-records?kind=deal&limit=200&include_deleted=true",
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "capture lists deals: {body}");
    let (status, body) = send(
        &app,
        crm_request(
            &human,
            &token,
            "PUT",
            "/external-records/deal/party:lead@lead.example",
            Some(capture_suggestion(1)),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "capture writes a suggestion: {body}"
    );

    // The next run exchanges again and stays the same worker.
    let (status, second) = device_post(&app, &human, "crm-capture-agent-exchange").await;
    assert_eq!(status, StatusCode::OK, "{second}");
    assert_eq!(
        second["principal"],
        principal.as_str(),
        "one worker per device"
    );
    let exchanged: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='human_crm_capture_agent_exchanged'",
    )
    .bind(human.company_id)
    .fetch_one(&pool)
    .await
    .expect("exchange receipts");
    assert_eq!(exchanged, 2, "every exchange is receipted");
}

#[sqlx::test(migrations = "./migrations")]
async fn crm_capture_is_refused_to_members_and_lapses_with_the_device(pool: PgPool) {
    let member = seed(&pool, "crm-capture-member", "member").await;
    let app = app(&pool);
    let (status, body) = device_post(&app, &member, "crm-capture-agent-exchange").await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "a member cannot enroll capture: {body}"
    );
    let refusals: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='human_crm_capture_agent_exchange_refused'",
    )
    .bind(member.company_id)
    .fetch_one(&pool)
    .await
    .expect("refusal receipts");
    assert_eq!(refusals, 1, "the refusal is receipted");

    let owner = seed(&pool, "crm-capture-lapse", "owner").await;
    let (status, body) = device_post(&app, &owner, "crm-capture-agent-exchange").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let token = body["credential"].as_str().expect("credential").to_owned();
    sqlx::query(
        "UPDATE company_device_authorizations SET status='revoked', revoked_at=now() WHERE membership_id=$1",
    )
    .bind(owner.membership_id)
    .execute(&pool)
    .await
    .expect("revoke device");
    let (status, body) = send(
        &app,
        crm_request(
            &owner,
            &token,
            "PUT",
            "/external-records/deal/party:lead@lead.example",
            Some(capture_suggestion(1)),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "a revoked device's capture token is dead: {body}"
    );
}
