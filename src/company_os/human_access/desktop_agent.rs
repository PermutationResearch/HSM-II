//! Exchange device authority for the separate, tasks-only desktop worker.
//!
//! Human credentials remain human credentials. The protected SQL issuer owns
//! worker/delegation creation and rechecks the live owner/admin device chain.

use super::*;

const DESKTOP_TOKEN_MINUTES: i64 = 60;
/// The protected issuer keeps one live delegation for each of these scopes.
const DESKTOP_SCOPES: [&str; 2] = [
    super::super::work_package_governance::SCOPE_TASKS,
    super::super::work_package_governance::SCOPE_ASSIGNMENTS,
];

pub(super) async fn exchange_desktop_agent(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|db| db_err("desktop agent exchange begin", db))?;
    let result = issue_in_transaction(&mut tx, company_id, &headers, &body).await;
    match result {
        Ok(response) => {
            tx.commit()
                .await
                .map_err(|db| db_err("desktop agent exchange commit", db))?;
            Ok(Json(response))
        }
        Err(refusal) => {
            if let Err(db) = tx.rollback().await {
                tracing::warn!(%company_id, %db, "desktop agent exchange rollback failed");
            }
            if refusal.0.is_client_error() {
                super::super::http_worker::record_governance_refusal(
                    &st,
                    company_id,
                    "unknown",
                    "human_desktop_agent_exchange_refused",
                    "company",
                    company_id.to_string(),
                    refusal.0,
                    &refusal.1 .0,
                )
                .await;
            }
            Err(refusal)
        }
    }
}

async fn issue_in_transaction(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, (StatusCode, Json<Value>)> {
    // There are no client-controlled actor, scope, lifetime or worker fields.
    if !body.is_empty() {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "desktop_exchange_body_not_empty",
            "Desktop authorization does not accept request fields",
        ));
    }
    let path = format!("/api/company/companies/{company_id}/human-access/desktop-agent-exchange");
    let device = verify_device_request_tx(tx, headers, "POST", &path, &body_digest(b"")).await?;
    // Discovery uses SELECT only. The issuer takes the authority row locks
    // and revalidates all of these conditions atomically before issuance.
    let (authorization_id, role): (Uuid, String) = sqlx::query_as(
        r#"SELECT device_authorization.id, membership.role
             FROM company_device_authorizations device_authorization
             JOIN company_human_memberships membership
               ON membership.id=device_authorization.membership_id
              AND membership.company_id=device_authorization.company_id
             JOIN human_identities identity ON identity.id=membership.human_identity_id
            WHERE device_authorization.company_id=$1 AND device_authorization.device_id=$2
              AND membership.human_identity_id=$3
              AND device_authorization.status='active'
              AND (device_authorization.expires_at IS NULL OR device_authorization.expires_at>clock_timestamp())
              AND membership.status='active'
              AND identity.status='active'"#,
    )
    .bind(company_id)
    .bind(device.device_id)
    .bind(device.human_identity_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|db| db_err("desktop agent exchange authorization", db))?
    .ok_or_else(|| {
        error(
            StatusCode::FORBIDDEN,
            "device_not_authorized",
            "An active owner or administrator must authorize this device for desktop chat",
        )
    })?;
    if !matches!(role.as_str(), "owner" | "admin") {
        return Err(error(
            StatusCode::FORBIDDEN,
            "not_owner_admin",
            "Only a company owner or administrator can start desktop chat on this device",
        ));
    }
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut **tx)
        .await
        .map_err(|db| db_err("desktop agent exchange tenant context", db))?;
    let credential = mint_principal_token();
    let issued = sqlx::query("SELECT * FROM company_human_desktop_agent_token_issue($1,$2,$3,$4)")
        .bind(company_id)
        .bind(authorization_id)
        .bind(hash_principal_token(&credential))
        .bind(DESKTOP_TOKEN_MINUTES)
        .fetch_one(&mut **tx)
        .await
        .map_err(|db| {
            if db.as_database_error().and_then(|db| db.code()).as_deref() == Some("42501") {
                error(
                    StatusCode::FORBIDDEN,
                    "device_not_authorized",
                    "An active owner or administrator must authorize this device for desktop chat",
                )
            } else {
                db_err("desktop agent exchange issue", db)
            }
        })?;
    let grantor = issued.get::<String, _>("grantor");
    let principal = issued.get::<String, _>("principal");
    let agent_id = issued.get::<Uuid, _>("agent_id");
    let token_id = issued.get::<Uuid, _>("token_id");
    let delegation_id = issued.get::<Uuid, _>("delegation_id");
    let expires_at = issued.get::<String, _>("expires_at");
    sqlx::query(
        "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,origin) VALUES($1,$2,'human_desktop_agent_exchanged','company_agent',$3,$4,'system')",
    )
    .bind(company_id)
    .bind(&grantor)
    .bind(agent_id.to_string())
    .bind(sqlx::types::Json(json!({
        "device_id": device.device_id,
        "human_identity_id": device.human_identity_id,
        "device_authorization_id": authorization_id,
        "principal": principal,
        "token_id": token_id,
        "delegation_id": delegation_id,
        "scopes": DESKTOP_SCOPES,
        "expires_at": expires_at,
        "created_agent": issued.get::<bool, _>("created_agent"),
    })))
    .execute(&mut **tx)
    .await
    .map_err(|db| db_err("desktop agent exchange receipt", db))?;
    Ok(json!({
        "ok": true,
        "company_id": company_id,
        "principal": principal,
        "granted_by": grantor,
        "agent_id": agent_id,
        "role": "worker",
        "scope": super::super::work_package_governance::SCOPE_TASKS,
        "scopes": DESKTOP_SCOPES,
        "expires_at": expires_at,
        "credential": credential,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use ed25519_dalek::{Signer, SigningKey};
    use tower::ServiceExt;

    struct Fixture {
        company_id: Uuid,
        membership_id: Uuid,
        authorization_id: Uuid,
        device_id: Uuid,
        signing_key: SigningKey,
    }

    async fn fixture(pool: &sqlx::PgPool) -> Fixture {
        let company_id = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,'Desktop Exchange') RETURNING id",
        )
        .bind(format!("desktop-exchange-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .unwrap();
        let human_id: Uuid = sqlx::query_scalar(
            "INSERT INTO human_identities(display_name) VALUES('Desktop Owner') RETURNING id",
        )
        .fetch_one(pool)
        .await
        .unwrap();
        let signing_key = SigningKey::from_bytes(&[17; 32]);
        let public_key = signing_key.verifying_key().to_bytes();
        let device_id = sqlx::query_scalar(
            "INSERT INTO human_devices(human_identity_id,display_name,public_key_base64,key_thumbprint) VALUES($1,'Desktop Device',$2,$3) RETURNING id",
        )
        .bind(human_id)
        .bind(BASE64.encode(public_key))
        .bind(body_digest(&public_key))
        .fetch_one(pool)
        .await
        .unwrap();
        let membership_id = sqlx::query_scalar(
            "INSERT INTO company_human_memberships(company_id,human_identity_id,role,approved_by_principal_kind,approved_by_principal_id) VALUES($1,$2,'owner','company_agent',$3) RETURNING id",
        )
        .bind(company_id)
        .bind(human_id)
        .bind(Uuid::new_v4())
        .fetch_one(pool)
        .await
        .unwrap();
        let authorization_id = sqlx::query_scalar(
            "INSERT INTO company_device_authorizations(company_id,membership_id,device_id,approved_by_principal_kind,approved_by_principal_id,approval_source) VALUES($1,$2,$3,'company_agent',$4,'owner_approval') RETURNING id",
        )
        .bind(company_id)
        .bind(membership_id)
        .bind(device_id)
        .bind(Uuid::new_v4())
        .fetch_one(pool)
        .await
        .unwrap();
        Fixture {
            company_id,
            membership_id,
            authorization_id,
            device_id,
            signing_key,
        }
    }

    fn request(fixture: &Fixture, signed_suffix: &str, body: &str) -> Request<Body> {
        let path = format!(
            "/api/company/companies/{}/human-access/desktop-agent-exchange",
            fixture.company_id,
        );
        let signed_path = format!(
            "/api/company/companies/{}/human-access/{signed_suffix}",
            fixture.company_id,
        );
        let timestamp = Utc::now().timestamp();
        let nonce = Uuid::new_v4();
        let proof = canonical_device_proof(
            fixture.device_id,
            timestamp,
            nonce,
            "POST",
            &signed_path,
            &body_digest(b""),
        );
        Request::builder()
            .method("POST")
            .uri(path)
            .header(DEVICE_ID_HEADER, fixture.device_id.to_string())
            .header(DEVICE_TIME_HEADER, timestamp.to_string())
            .header(DEVICE_NONCE_HEADER, nonce.to_string())
            .header(
                DEVICE_SIGNATURE_HEADER,
                BASE64.encode(fixture.signing_key.sign(proof.as_bytes()).to_bytes()),
            )
            .body(Body::from(body.to_owned()))
            .unwrap()
    }

    async fn response_body(response: axum::response::Response) -> (StatusCode, Value) {
        let status = response.status();
        let body = axum::body::to_bytes(response.into_body(), 64 * 1024)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&body)
                .unwrap_or_else(|_| json!({ "raw_body": String::from_utf8_lossy(&body) })),
        )
    }

    /// The production runtime role, so grants on the protected functions are exercised.
    async fn runtime_pool(pool: &sqlx::PgPool) -> sqlx::PgPool {
        sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .after_connect(|connection, _| {
                Box::pin(async move {
                    sqlx::query("SET ROLE hsm_company_runtime")
                        .execute(connection)
                        .await?;
                    Ok(())
                })
            })
            .connect_with(pool.connect_options().as_ref().clone())
            .await
            .unwrap()
    }

    async fn refusal_count(pool: &sqlx::PgPool, company_id: Uuid) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='human_desktop_agent_exchange_refused'")
            .bind(company_id).fetch_one(pool).await.unwrap()
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn desktop_agent_exchange_issues_task_worker_without_replacing_cli(pool: sqlx::PgPool) {
        let fixture = fixture(&pool).await;
        let cli_access = mint_principal_token();
        let cli_refresh = mint_principal_token();
        let mut tx = pool.begin().await.unwrap();
        sqlx::query("SELECT company_set_tenant_context($1)")
            .bind(fixture.company_id)
            .execute(&mut *tx)
            .await
            .unwrap();
        let cli = sqlx::query("SELECT * FROM company_human_cli_session_issue($1,$2,$3,$4,$5,$6)")
            .bind(fixture.company_id)
            .bind(fixture.authorization_id)
            .bind(format!(
                "companyos-cli-{}",
                &Uuid::new_v4().simple().to_string()[..20]
            ))
            .bind(Uuid::new_v4())
            .bind(hash_principal_token(&cli_access))
            .bind(hash_principal_token(&cli_refresh))
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        let cli_access_id = cli.get::<Uuid, _>("access_token_id");
        let cli_refresh_id = cli.get::<Uuid, _>("refresh_token_id");
        tx.commit().await.unwrap();
        let runtime = runtime_pool(&pool).await;
        let app = super::super::router().with_state(ConsoleState::new(
            "/tmp/desktop-agent-exchange-test".into(),
            Some(runtime.clone()),
        ));
        let mut worker = Value::Null;
        for _ in 0..2 {
            let (status, body) = response_body(
                app.clone()
                    .oneshot(request(&fixture, "desktop-agent-exchange", ""))
                    .await
                    .unwrap(),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "exchange failed: {body}");
            assert_eq!(body["scope"], "company_os:tasks");
            assert_eq!(
                body["scopes"],
                json!(["company_os:tasks", "company_os:assignments"]),
                "the worker carries exactly the task and assignment scopes"
            );
            assert_eq!(body["role"], "worker");
            if worker.is_null() {
                worker = body["agent_id"].clone();
            }
            assert_eq!(
                body["agent_id"], worker,
                "renewal must retain the device worker"
            );
            let token = body["credential"].as_str().unwrap();
            let discovered: String = sqlx::query_scalar(
                "SELECT principal_kind FROM company_find_active_principal_token($1)",
            )
            .bind(hash_principal_token(token))
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(
                discovered, "company_agent",
                "mutation discovery must admit the exchanged identity"
            );
        }
        let active_cli: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_principal_tokens WHERE id=ANY($1) AND status='active'",
        )
        .bind(vec![cli_access_id, cli_refresh_id])
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            active_cli, 2,
            "desktop renewal must preserve the terminal CLI session"
        );
        let receipts: i64 = sqlx::query_scalar("SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='human_desktop_agent_exchanged'")
            .bind(fixture.company_id).fetch_one(&pool).await.unwrap();
        assert_eq!(
            receipts, 2,
            "each successful issuance must commit its receipt"
        );
        // Query by agent ID, independent of its generated worker name.
        let worker_scopes: Vec<String> = sqlx::query_scalar("SELECT action_scope FROM company_delegations WHERE company_id=$1 AND grantee_id=$2 AND status='active' ORDER BY action_scope")
            .bind(fixture.company_id).bind(Uuid::parse_str(worker.as_str().unwrap()).unwrap())
            .fetch_all(&pool).await.unwrap();
        assert_eq!(
            worker_scopes,
            vec![
                "company_os:assignments".to_owned(),
                "company_os:tasks".to_owned()
            ],
            "renewal keeps one live delegation per desktop scope"
        );
        runtime.close().await;
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn desktop_agent_exchange_refuses_revoked_devices_and_non_admins(pool: sqlx::PgPool) {
        let fixture = fixture(&pool).await;
        let app = super::super::router().with_state(ConsoleState::new(
            "/tmp/desktop-agent-refusal-test".into(),
            Some(pool.clone()),
        ));
        sqlx::query("UPDATE company_human_memberships SET role='member' WHERE id=$1")
            .bind(fixture.membership_id)
            .execute(&pool)
            .await
            .unwrap();
        let (status, body) = response_body(
            app.clone()
                .oneshot(request(&fixture, "desktop-agent-exchange", ""))
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "member must not receive a worker: {body}"
        );
        assert_eq!(refusal_count(&pool, fixture.company_id).await, 1);
        sqlx::query("UPDATE company_human_memberships SET role='owner' WHERE id=$1")
            .bind(fixture.membership_id)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("UPDATE company_device_authorizations SET status='revoked',revoked_at=clock_timestamp(),revocation_reason='test revocation' WHERE id=$1")
            .bind(fixture.authorization_id)
            .execute(&pool)
            .await
            .unwrap();
        let (status, body) = response_body(
            app.oneshot(request(&fixture, "desktop-agent-exchange", ""))
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "revoked device must not receive a worker: {body}"
        );
        assert_eq!(refusal_count(&pool, fixture.company_id).await, 2);
        let workers: i64 = sqlx::query_scalar("SELECT count(*) FROM company_agents WHERE company_id=$1 AND adapter_type='zeron-desktop'")
            .bind(fixture.company_id).fetch_one(&pool).await.unwrap();
        assert_eq!(workers, 0, "refused requests must issue no worker");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn desktop_agent_exchange_binds_empty_body_proof_to_exact_path(pool: sqlx::PgPool) {
        let fixture = fixture(&pool).await;
        let app = super::super::router().with_state(ConsoleState::new(
            "/tmp/desktop-agent-proof-test".into(),
            Some(pool.clone()),
        ));
        let (status, body) = response_body(
            app.clone()
                .oneshot(request(&fixture, "principal-exchange", ""))
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "human-read proof must not authorize a worker: {body}"
        );
        assert_eq!(refusal_count(&pool, fixture.company_id).await, 1);
        let (status, body) = response_body(
            app.oneshot(request(
                &fixture,
                "desktop-agent-exchange",
                r#"{"actor":"owner","scope":"company_os:*"}"#,
            ))
            .await
            .unwrap(),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "client fields must not choose authority: {body}"
        );
        assert_eq!(refusal_count(&pool, fixture.company_id).await, 2);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn desktop_agent_exchange_rejects_replayed_device_proof(pool: sqlx::PgPool) {
        let fixture = fixture(&pool).await;
        let app = super::super::router().with_state(ConsoleState::new(
            "/tmp/desktop-agent-replay-test".into(),
            Some(pool.clone()),
        ));
        let signed = request(&fixture, "desktop-agent-exchange", "");
        let mut replay = Request::builder()
            .method("POST")
            .uri(signed.uri().clone())
            .body(Body::empty())
            .unwrap();
        *replay.headers_mut() = signed.headers().clone();
        let (status, body) = response_body(app.clone().oneshot(signed).await.unwrap()).await;
        assert_eq!(status, StatusCode::OK, "first exchange failed: {body}");
        let (status, body) = response_body(app.oneshot(replay).await.unwrap()).await;
        assert_eq!(
            status,
            StatusCode::CONFLICT,
            "proof replay must fail: {body}"
        );
        assert_eq!(refusal_count(&pool, fixture.company_id).await, 1);
        let tokens: i64 =
            sqlx::query_scalar("SELECT count(*) FROM company_principal_tokens WHERE company_id=$1")
                .bind(fixture.company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(tokens, 1, "a replay must not mint a second token");
    }
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn owner_device_worker_assigns_work_until_its_human_loses_owner_authority(
        pool: sqlx::PgPool,
    ) {
        let fixture = fixture(&pool).await;
        // A flat chart: neither agent reports to the other, as in a fresh company.
        sqlx::query(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'builder','worker','active')",
        )
        .bind(fixture.company_id)
        .execute(&pool)
        .await
        .unwrap();
        let runtime = runtime_pool(&pool).await;
        let app = super::super::router()
            .merge(super::super::super::http_tasks::router())
            .with_state(ConsoleState::new(
                "/tmp/desktop-agent-assignment-test".into(),
                Some(runtime.clone()),
            ));
        let (status, body) = response_body(
            app.clone()
                .oneshot(request(&fixture, "desktop-agent-exchange", ""))
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "exchange failed: {body}");
        let token = body["credential"].as_str().unwrap().to_owned();
        let worker = body["principal"].as_str().unwrap().to_owned();
        let create = |title: &str| {
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/company/companies/{}/tasks",
                    fixture.company_id
                ))
                .header(PRINCIPAL_TOKEN_HEADER, token.as_str())
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({ "title": title, "owner_persona": "builder", "actor": worker })
                        .to_string(),
                ))
                .unwrap()
        };

        let (status, body) = response_body(
            app.clone()
                .oneshot(create("assigned by desktop"))
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "an owner device worker may assign like its owner: {body}"
        );
        assert_eq!(body["task"]["owner_persona"], "builder");

        sqlx::query("UPDATE company_human_memberships SET role='member' WHERE id=$1")
            .bind(fixture.membership_id)
            .execute(&pool)
            .await
            .unwrap();
        let (status, body) = response_body(
            app.oneshot(create("assigned after demotion"))
                .await
                .unwrap(),
        )
        .await;
        // Demotion lapses the human's desktop workers outright
        // (company_human_desktop_agents_lapse), so the worker no longer even
        // authenticates.
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "a demoted human's device worker keeps no assignment authority: {body}"
        );
        let worker_status: String = sqlx::query_scalar(
            "SELECT status FROM company_principal_tokens WHERE company_id=$1 AND principal=$2",
        )
        .bind(fixture.company_id)
        .bind(&worker)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            worker_status, "revoked",
            "demotion revokes the device worker"
        );
        let assigned: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM tasks WHERE company_id=$1 AND owner_persona='builder'",
        )
        .bind(fixture.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(assigned, 1, "the refused assignment must not create a task");
        runtime.close().await;
    }
}
