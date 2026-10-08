//! Real admission and signed capability authority with a single database connection.
use super::*;
use axum::http::StatusCode;
use hyper_stigmergy::{
    company_os::work_package_governance::hash_principal_token,
    console::{console_router, ConsoleState},
};
use std::time::Duration as WaitDuration;

const BEARER: &str = "application-admission-test-bearer";
struct TransportEnvironment(Option<String>);
impl TransportEnvironment {
    fn new() -> Self {
        let previous = std::env::var("HSM_COMPANY_API_BEARER_TOKEN").ok();
        std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", BEARER);
        Self(previous)
    }
}
impl Drop for TransportEnvironment {
    fn drop(&mut self) {
        match &self.0 {
            Some(value) => std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", value),
            None => std::env::remove_var("HSM_COMPANY_API_BEARER_TOKEN"),
        }
    }
}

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

async fn post(
    app: &Router,
    fixture: &Fixture,
    principal: &str,
    capability: &CapabilityToken,
    expected: Option<i64>,
    action: Value,
) -> Result<(StatusCode, Value), String> {
    let input = json!({"operation":"application","namespace":"applications","applicationId":"counter","expectedVersion":expected,"action":action});
    let request = Request::builder()
        .method("POST")
        .uri(format!(
            "/api/company/companies/{}/extensions/applications",
            fixture.company
        ))
        .header("authorization", format!("Bearer {BEARER}"))
        .header("x-hsm-principal-token", principal)
        .header("content-type", "application/json")
        .body(Body::from(
            json!({"invocationId":Uuid::new_v4(),"token":capability,"input":input}).to_string(),
        ))
        .unwrap();
    let response = tokio::time::timeout(WaitDuration::from_secs(3), app.clone().oneshot(request))
        .await
        .map_err(|_| "application HTTP request timed out with one database connection".to_string())?
        .map_err(|error| error.to_string())?;
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .map_err(|error| error.to_string())?;
    let body = serde_json::from_slice(&bytes).map_err(|error| format!("HTTP {status}: {error}"))?;
    Ok((status, body))
}

#[sqlx::test(migrations = false)]
async fn admitted_application_write_completes_with_one_connection_and_retains_revocation(
    pool: PgPool,
) {
    let _environment = TransportEnvironment::new();
    let fixture = fixture(&pool).await;
    let principal = seed_human(&pool, fixture.company, "application-owner", "owner").await;
    let bounded = PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(WaitDuration::from_secs(10))
        .connect_with(pool.connect_options().as_ref().clone())
        .await
        .unwrap();
    let app = console_router(ConsoleState::new(
        PathBuf::from("/private/tmp/application-admission"),
        Some(bounded.clone()),
    ));
    let outcome: Result<(), String> = async {
        let (status, installed) = post(
            &app,
            &fixture,
            &principal,
            &fixture.token,
            None,
            install(1, Some(0), 1),
        )
        .await?;
        if status != StatusCode::OK {
            return Err(format!(
                "admitted application installation failed: HTTP {status}: {installed}"
            ));
        }
        let before = inspect(&host(&pool, &fixture), &fixture.token).await;
        let revoked = token(&pool, &fixture, true).await;
        extension_trust::revoke_capability_token(
            &pool,
            fixture.company,
            Uuid::parse_str(&revoked.token_id).unwrap(),
        )
        .await
        .unwrap();
        let (denied, body) = post(
            &app,
            &fixture,
            &principal,
            &revoked,
            Some(version(&installed)),
            call(),
        )
        .await?;
        if denied != StatusCode::UNPROCESSABLE_ENTITY {
            return Err(format!(
                "revoked capability must be refused: HTTP {denied}: {body}"
            ));
        }
        let after = inspect(&host(&pool, &fixture), &fixture.token).await;
        if after != before {
            return Err("revoked application invocation changed retained state".into());
        }
        let receipts: i64 = sqlx::query_scalar("SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='extension_application_refused' AND subject_id=$2")
            .bind(fixture.company)
            .bind(fixture.extension.id.to_string())
            .fetch_one(&pool)
            .await
            .unwrap();
        if receipts == 0 {
            return Err("revoked application invocation emitted no refusal receipt".into());
        }
        Ok(())
    }
    .await;
    bounded.close().await;
    outcome.expect("public application admission must release the guard and preserve scoped mutation authority");
}
