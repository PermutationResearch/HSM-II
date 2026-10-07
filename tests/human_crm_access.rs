//! The Console CRM, driven the way the Console drives it: as a person.
//!
//! The Console proxy authenticates people with the `human_membership` principal
//! minted by `human-access/principal-exchange`, so every route the CRM page
//! calls must accept that principal. These tests serve the real
//! `console_router` against a migrated database.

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
    let signing_key = SigningKey::from_bytes(&[37; 32]);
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
        device_id,
        signing_key,
    }
}

/// The person's company principal, minted exactly as the Console proxy mints it.
async fn human_principal(app: &Router, human: &Human) -> String {
    let path = format!(
        "/api/company/companies/{}/human-access/principal-exchange",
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
    let (status, body) = send(app, request).await;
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

#[sqlx::test(migrations = "./migrations")]
async fn a_person_can_load_the_crm(pool: PgPool) {
    let human = seed(&pool, "crm-person-reads", "member").await;
    let app = app(&pool);
    let token = human_principal(&app, &human).await;

    let refused: Vec<String> = {
        let mut refused = Vec::new();
        for route in CRM_READS {
            let (status, body) = send(&app, crm_request(&human, &token, "GET", route, None)).await;
            if !status.is_success() {
                refused.push(format!("GET {route} -> {status} {body}"));
            }
        }
        refused
    };
    assert!(
        refused.is_empty(),
        "the CRM page must load for a person:\n{}",
        refused.join("\n")
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_person_reads_only_what_the_crm_shows(pool: PgPool) {
    let human = seed(&pool, "crm-person-boundary", "member").await;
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
