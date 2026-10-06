//! Host-owned email link sign-in. Delivery is fail closed until a reviewed
//! server sender is installed. The SQL state and injected sender seam are
//! durable and testable without exposing an email token through the API.

use super::*;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rand::RngCore;
use std::future::Future;

type ApiError = (StatusCode, Json<Value>);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartBody {
    email: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VerifyBody {
    token: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PollBody {
    request_id: Uuid,
    client_secret: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CompleteBody {
    request_id: Uuid,
    client_secret: String,
    display_name: String,
    device_name: String,
    public_key_base64: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionBody {
    device_id: Uuid,
    session_secret: String,
}

fn unavailable() -> ApiError {
    error(
        StatusCode::SERVICE_UNAVAILABLE,
        "email_signin_unavailable",
        "Email sign-in is not available on this Company OS host",
    )
}

fn pool(st: &ConsoleState) -> Result<&sqlx::PgPool, ApiError> {
    st.company_db_human_exchange
        .as_ref()
        .ok_or_else(unavailable)
}

fn opaque() -> String {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

fn normalize(email: &str) -> Option<String> {
    let email = email.trim().to_ascii_lowercase();
    if email.len() > 254 || !email.is_ascii() || email.bytes().any(|b| b.is_ascii_whitespace()) {
        return None;
    }
    let (local, domain) = email.split_once('@')?;
    if local.is_empty()
        || domain.is_empty()
        || domain.contains('@')
        || !domain.contains('.')
        || domain.starts_with('.')
        || domain.ends_with('.')
    {
        return None;
    }
    Some(email)
}

fn opaque_shape(secret: &str) -> bool {
    secret.len() == 43
        && secret
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn public_link(public_url: &str, token: &str) -> Option<String> {
    let url = reqwest::Url::parse(public_url).ok()?;
    let loopback = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if (url.scheme() != "https" && !(url.scheme() == "http" && loopback))
        || url.username() != ""
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let mut link = url.join("/operator-login/verify").ok()?;
    // A fragment stays in the browser and is never sent to the web server,
    // access logs, or Referer headers.
    link.set_fragment(Some(&format!("token={token}")));
    Some(link.to_string())
}

// Delivery is injected by the host; no external provider is called here.
async fn start_with_sender<F, Fut>(
    db: &sqlx::PgPool,
    raw_email: &str,
    public_url: &str,
    sender: F,
) -> Result<Value, ApiError>
where
    F: FnOnce(String, String) -> Fut,
    Fut: Future<Output = Result<(), ()>>,
{
    let email = normalize(raw_email).ok_or_else(|| {
        error(
            StatusCode::BAD_REQUEST,
            "email_invalid",
            "Enter a valid email address",
        )
    })?;
    let email_token = opaque();
    let link = public_link(public_url, &email_token).ok_or_else(unavailable)?;
    let client_secret = opaque();
    let started: Result<(Uuid, String, bool), sqlx::Error> = sqlx::query_as(
        "SELECT request_id,expires_at,should_send FROM company_email_signin_start($1,$2,$3,$4)",
    )
    .bind(&email)
    .bind(body_digest(email.as_bytes()))
    .bind(body_digest(email_token.as_bytes()))
    .bind(body_digest(client_secret.as_bytes()))
    .fetch_one(db)
    .await;
    let (request_id, expires_at, should_send) = match started {
        Ok(row) => row,
        Err(ref e) if e.as_database_error().and_then(|d| d.code()).as_deref() == Some("54000") => {
            return Err(error(
                StatusCode::TOO_MANY_REQUESTS,
                "email_signin_capacity",
                "Email sign-in is temporarily busy",
            ))
        }
        Err(e) => return Err(db_err("email sign-in start", e)),
    };
    if should_send {
        let submitted = sender(email, link).await.is_ok();
        let marked: Result<bool, sqlx::Error> =
            sqlx::query_scalar("SELECT company_email_signin_delivery_set($1,$2,$3)")
                .bind(request_id)
                .bind(body_digest(client_secret.as_bytes()))
                .bind(submitted)
                .fetch_one(db)
                .await;
        if !submitted || !matches!(marked, Ok(true)) {
            // Same public response for known and unknown addresses. A failed
            // submission or ledger write leaves the link unusable.
            tracing::warn!("host email sign-in delivery was not activated");
        }
    }
    Ok(json!({"ok":true,"request_id":request_id,
              "client_secret":client_secret,"expires_at":expires_at}))
}

async fn verify_token(db: &sqlx::PgPool, token: &str) -> Result<bool, ApiError> {
    if !opaque_shape(token) {
        return Ok(false);
    }
    sqlx::query_scalar("SELECT company_email_signin_verify($1)")
        .bind(body_digest(token.as_bytes()))
        .fetch_one(db)
        .await
        .map_err(|e| db_err("email sign-in verify", e))
}

async fn status_state(db: &sqlx::PgPool, id: Uuid, secret: &str) -> Result<String, ApiError> {
    if !opaque_shape(secret) {
        return Ok("expired".to_owned());
    }
    sqlx::query_scalar("SELECT company_email_signin_status($1,$2)")
        .bind(id)
        .bind(body_digest(secret.as_bytes()))
        .fetch_one(db)
        .await
        .map_err(|e| db_err("email sign-in status", e))
}

async fn complete_device(db: &sqlx::PgPool, body: CompleteBody) -> Result<Value, ApiError> {
    let display_name = body.display_name.trim();
    let device_name = body.device_name.trim();
    if !opaque_shape(&body.client_secret)
        || display_name.is_empty()
        || display_name.len() > 160
        || device_name.is_empty()
        || device_name.len() > 160
    {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "email_signin_device_invalid",
            "A valid device and sign-in request are required",
        ));
    }
    let key = BASE64
        .decode(body.public_key_base64.trim())
        .map_err(|_| bad_request("publicKeyBase64 must be a base64 Ed25519 public key"))?;
    let key: [u8; 32] = key
        .try_into()
        .map_err(|_| bad_request("publicKeyBase64 must contain exactly 32 bytes"))?;
    VerifyingKey::from_bytes(&key)
        .map_err(|_| bad_request("publicKeyBase64 is not a valid Ed25519 public key"))?;
    let session_secret = opaque();
    let result: Result<(Uuid, String, Uuid, String, String), sqlx::Error> = sqlx::query_as(
        "SELECT identity_id,identity_display_name,device_id,device_display_name,session_expires_at
           FROM company_email_signin_complete($1,$2,$3,$4,$5,$6,$7)",
    )
    .bind(body.request_id)
    .bind(body_digest(body.client_secret.as_bytes()))
    .bind(display_name)
    .bind(device_name)
    .bind(BASE64.encode(key))
    .bind(body_digest(&key))
    .bind(body_digest(session_secret.as_bytes()))
    .fetch_one(db)
    .await;
    let (identity_id, identity_name, device_id, saved_device_name, expires_at) = match result {
        Ok(row) => row,
        Err(sqlx::Error::RowNotFound) => {
            return Err(error(
                StatusCode::CONFLICT,
                "email_signin_not_ready",
                "Verify the email link before registering this device",
            ))
        }
        Err(ref e) if e.as_database_error().and_then(|d| d.code()).as_deref() == Some("42501") => {
            return Err(error(
                StatusCode::CONFLICT,
                "email_signin_not_ready",
                "Verify the email link before registering this device",
            ))
        }
        Err(ref e) if e.as_database_error().and_then(|d| d.code()).as_deref() == Some("23505") => {
            return Err(error(
                StatusCode::CONFLICT,
                "device_already_registered",
                "This device is already registered",
            ))
        }
        Err(ref e) if e.as_database_error().and_then(|d| d.code()).as_deref() == Some("54000") => {
            return Err(error(
                StatusCode::CONFLICT,
                "email_signin_membership_capacity",
                "This account has too many active companies for email sign-in",
            ))
        }
        Err(e) => return Err(db_err("email sign-in complete", e)),
    };
    Ok(json!({"ok":true,
              "identity":{"id":identity_id,"displayName":identity_name},
              "device":{"id":device_id,"displayName":saved_device_name},
              "session":{"secret":session_secret,"expires_at":expires_at}}))
}

async fn validate_session(
    db: &sqlx::PgPool,
    device_id: Uuid,
    secret: &str,
) -> Result<Option<(Uuid, Uuid)>, ApiError> {
    if !opaque_shape(secret) {
        return Ok(None);
    }
    sqlx::query_as("SELECT identity_id,device_id FROM company_email_signin_session_validate($1,$2)")
        .bind(device_id)
        .bind(body_digest(secret.as_bytes()))
        .fetch_optional(db)
        .await
        .map_err(|e| db_err("email sign-in session", e))
}

async fn revoke_session(
    db: &sqlx::PgPool,
    device_id: Uuid,
    secret: &str,
) -> Result<bool, ApiError> {
    if !opaque_shape(secret) {
        return Ok(false);
    }
    sqlx::query_scalar("SELECT company_email_signin_session_revoke($1,$2)")
        .bind(device_id)
        .bind(body_digest(secret.as_bytes()))
        .fetch_one(db)
        .await
        .map_err(|e| db_err("email sign-in session revoke", e))
}

pub(super) fn router() -> Router<ConsoleState> {
    Router::new()
        .route("/api/company/human-access/email-signin/start", post(start))
        .route(
            "/api/company/human-access/email-signin/verify",
            post(verify),
        )
        .route(
            "/api/company/human-access/email-signin/status",
            post(status),
        )
        .route(
            "/api/company/human-access/email-signin/complete",
            post(complete),
        )
        .route(
            "/api/company/human-access/email-signin/session",
            post(session),
        )
        .route(
            "/api/company/human-access/email-signin/revoke",
            post(revoke),
        )
}

async fn start(
    State(_st): State<ConsoleState>,
    Json(_body): Json<StartBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    // Delivery is disabled on this host. Never create a usable intent until an
    // authorized sender is configured and this route is explicitly wired to it.
    Err(unavailable())
}
async fn verify(
    State(st): State<ConsoleState>,
    Json(body): Json<VerifyBody>,
) -> Result<Json<Value>, ApiError> {
    if !verify_token(pool(&st)?, &body.token).await? {
        return Err(error(
            StatusCode::GONE,
            "email_signin_link_invalid",
            "This sign-in link is invalid or expired",
        ));
    }
    Ok(Json(json!({"ok":true})))
}
async fn status(
    State(st): State<ConsoleState>,
    Json(body): Json<PollBody>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        json!({"state":status_state(pool(&st)?,body.request_id,&body.client_secret).await?}),
    ))
}
async fn complete(
    State(st): State<ConsoleState>,
    Json(body): Json<CompleteBody>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(complete_device(pool(&st)?, body).await?))
}
async fn session(
    State(st): State<ConsoleState>,
    Json(body): Json<SessionBody>,
) -> Result<Json<Value>, ApiError> {
    let (identity_id, device_id) =
        validate_session(pool(&st)?, body.device_id, &body.session_secret)
            .await?
            .ok_or_else(|| {
                error(
                    StatusCode::UNAUTHORIZED,
                    "device_session_invalid",
                    "Sign in on this device again",
                )
            })?;
    Ok(Json(
        json!({"ok":true,"identity_id":identity_id,"device_id":device_id}),
    ))
}

async fn revoke(
    State(st): State<ConsoleState>,
    Json(body): Json<SessionBody>,
) -> Result<Json<Value>, ApiError> {
    // The host only acknowledges a live revoke whose receipt committed with it.
    // Unknown, expired, and repeated secrets do not claim a successful logout.
    if !revoke_session(pool(&st)?, body.device_id, &body.session_secret).await? {
        return Err(error(
            StatusCode::UNAUTHORIZED,
            "device_session_invalid",
            "Sign in on this device again",
        ));
    }
    Ok(Json(json!({"ok":true})))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::SigningKey;
    use sqlx::PgPool;

    fn request_id(value: &Value) -> Uuid {
        Uuid::parse_str(value["request_id"].as_str().expect("request ID")).expect("UUID request ID")
    }

    fn token_from_link(link: &str) -> String {
        let url = reqwest::Url::parse(link).expect("sign-in URL");
        assert!(
            url.query().is_none(),
            "email token must not enter query logs"
        );
        url.fragment()
            .and_then(|fragment| fragment.strip_prefix("token="))
            .expect("token in browser-only fragment")
            .to_owned()
    }

    async fn issue(db: &PgPool, email: &str, deliver: bool) -> (Value, String) {
        let mut sent_link = None;
        let result = start_with_sender(db, email, "https://console.example/", |_, link| {
            sent_link = Some(link);
            std::future::ready(if deliver { Ok(()) } else { Err(()) })
        })
        .await
        .expect("generic sign-in start response");
        (result, sent_link.expect("sender was called"))
    }

    fn complete_body(result: &Value, seed: u8, name: &str) -> CompleteBody {
        let key = SigningKey::from_bytes(&[seed; 32]);
        CompleteBody {
            request_id: request_id(result),
            client_secret: result["client_secret"]
                .as_str()
                .expect("client secret")
                .to_owned(),
            display_name: name.to_owned(),
            device_name: "Test desktop".to_owned(),
            public_key_base64: BASE64.encode(key.verifying_key().to_bytes()),
        }
    }

    #[test]
    fn sign_in_link_keeps_token_in_browser_fragment() {
        let link =
            public_link("https://console.example/", "opaque-token").expect("configured public URL");
        assert_eq!(token_from_link(&link), "opaque-token");
        assert!(public_link("http://console.example/", "token").is_none());
        assert!(public_link("https://user:pass@console.example/", "token").is_none());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn session_revoke_requires_live_secret_and_writes_one_receipt(db: PgPool) {
        let (started, link) = issue(&db, "logout@example.test", true).await;
        assert!(verify_token(&db, &token_from_link(&link))
            .await
            .expect("verified email link"));
        let completed = complete_device(&db, complete_body(&started, 12, "Logout Person"))
            .await
            .expect("device sign-in");
        let device_id = Uuid::parse_str(completed["device"]["id"].as_str().expect("device ID"))
            .expect("device UUID");
        let secret = completed["session"]["secret"]
            .as_str()
            .expect("session secret");
        assert!(!revoke_session(&db, device_id, &"A".repeat(43))
            .await
            .expect("unknown secret refusal"));
        assert!(validate_session(&db, device_id, secret)
            .await
            .expect("session still live after wrong secret")
            .is_some());
        assert!(revoke_session(&db, device_id, secret)
            .await
            .expect("live session revoke"));
        assert_eq!(
            validate_session(&db, device_id, secret)
                .await
                .expect("session after logout"),
            None
        );
        assert!(!revoke_session(&db, device_id, secret)
            .await
            .expect("replay refusal"));
        let receipt_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM human_access_events
             WHERE device_id=$1 AND action='email_signin_session_revoked'
               AND reason_code='user_logout'",
        )
        .bind(device_id)
        .fetch_one(&db)
        .await
        .expect("logout receipt");
        assert_eq!(receipt_count, 1, "only the committed revoke is receipted");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn new_email_creates_identity_only_after_redemption_and_hash_only_session(db: PgPool) {
        let (started, link) = issue(&db, "new@example.test", true).await;
        let secret = started["client_secret"].as_str().expect("client secret");
        assert_eq!(
            status_state(&db, request_id(&started), secret)
                .await
                .expect("pending status"),
            "pending"
        );
        let pre_identity_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM human_identities WHERE normalized_email='new@example.test'",
        )
        .fetch_one(&db)
        .await
        .expect("identity count");
        assert_eq!(
            pre_identity_count, 0,
            "start alone must not create identity"
        );

        let token = token_from_link(&link);
        assert!(verify_token(&db, &token).await.expect("valid link"));
        assert_eq!(
            status_state(&db, request_id(&started), secret)
                .await
                .expect("verified status"),
            "verified"
        );
        let completed = complete_device(&db, complete_body(&started, 7, "New Person"))
            .await
            .expect("new identity completion");
        assert_eq!(completed["identity"]["displayName"], "New Person");
        let identity_id =
            Uuid::parse_str(completed["identity"]["id"].as_str().expect("identity ID"))
                .expect("identity UUID");
        let device_id = Uuid::parse_str(completed["device"]["id"].as_str().expect("device ID"))
            .expect("device UUID");
        let session_secret = completed["session"]["secret"]
            .as_str()
            .expect("session secret");
        assert_eq!(
            validate_session(&db, device_id, session_secret)
                .await
                .expect("session lookup"),
            Some((identity_id, device_id))
        );
        let stored_hash: String =
            sqlx::query_scalar("SELECT secret_hash FROM human_device_sessions WHERE device_id=$1")
                .bind(device_id)
                .fetch_one(&db)
                .await
                .expect("session hash");
        assert_eq!(stored_hash, body_digest(session_secret.as_bytes()));
        assert_ne!(stored_hash, session_secret);
        assert!(!verify_token(&db, &token).await.expect("replayed link"));
        let replay_receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM human_access_events
             WHERE action='email_signin_link_refused' AND subject_id=$1",
        )
        .bind(request_id(&started).to_string())
        .fetch_one(&db)
        .await
        .expect("replay receipt");
        assert_eq!(replay_receipts, 1, "known replay needs one refusal receipt");
        sqlx::query(
            "UPDATE human_devices SET status='revoked',revoked_at=clock_timestamp() WHERE id=$1",
        )
        .bind(device_id)
        .execute(&db)
        .await
        .expect("revoke signed-in device");
        assert_eq!(
            validate_session(&db, device_id, session_secret)
                .await
                .expect("session after device revocation"),
            None,
            "a live cookie must not survive device revocation"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn existing_verified_identity_keeps_profile_and_failed_delivery_stays_pending(
        db: PgPool,
    ) {
        let known_id: Uuid = sqlx::query_scalar(
            "INSERT INTO human_identities(display_name,normalized_email,email_verified_at)
             VALUES('Established Name','known@example.test',clock_timestamp()) RETURNING id",
        )
        .fetch_one(&db)
        .await
        .expect("known identity");
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name)
             VALUES('email-signin-existing-test','Email sign-in existing test') RETURNING id",
        )
        .fetch_one(&db)
        .await
        .expect("existing company");
        let owner_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status)
             VALUES($1,'owner','owner','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&db)
        .await
        .expect("company owner");
        let membership_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_human_memberships(
                 company_id,human_identity_id,role,approved_by_principal_kind,approved_by_principal_id)
             VALUES($1,$2,'member','company_agent',$3) RETURNING id",
        )
        .bind(company_id)
        .bind(known_id)
        .bind(owner_id)
        .fetch_one(&db)
        .await
        .expect("existing membership");
        let old_key = SigningKey::from_bytes(&[9; 32]).verifying_key().to_bytes();
        let old_device_id: Uuid = sqlx::query_scalar(
            "INSERT INTO human_devices(
                 human_identity_id,display_name,public_key_base64,key_thumbprint)
             VALUES($1,'Revoked desktop',$2,$3) RETURNING id",
        )
        .bind(known_id)
        .bind(BASE64.encode(old_key))
        .bind(body_digest(&old_key))
        .fetch_one(&db)
        .await
        .expect("old device");
        let old_authorization_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_device_authorizations(
                 company_id,membership_id,device_id,approved_by_principal_kind,
                 approved_by_principal_id,approval_source)
             VALUES($1,$2,$3,'company_agent',$4,'owner_approval') RETURNING id",
        )
        .bind(company_id)
        .bind(membership_id)
        .bind(old_device_id)
        .bind(owner_id)
        .fetch_one(&db)
        .await
        .expect("old authorization");
        sqlx::query(
            "UPDATE company_device_authorizations
             SET status='revoked',revoked_at=clock_timestamp() WHERE id=$1",
        )
        .bind(old_authorization_id)
        .execute(&db)
        .await
        .expect("revoke old authorization");
        let (known, known_link) = issue(&db, "known@example.test", true).await;
        let (unknown, _) = issue(&db, "unknown@example.test", true).await;
        assert_eq!(
            known
                .as_object()
                .expect("known response")
                .keys()
                .collect::<Vec<_>>(),
            unknown
                .as_object()
                .expect("new response")
                .keys()
                .collect::<Vec<_>>(),
            "known and new addresses need the same public response shape"
        );
        assert!(verify_token(&db, &token_from_link(&known_link))
            .await
            .expect("known email link"));
        let completed = complete_device(&db, complete_body(&known, 8, "Replacement Name"))
            .await
            .expect("existing identity completion");
        assert_eq!(completed["identity"]["id"], known_id.to_string());
        assert_eq!(completed["identity"]["displayName"], "Established Name");
        let saved_name: String =
            sqlx::query_scalar("SELECT display_name FROM human_identities WHERE id=$1")
                .bind(known_id)
                .fetch_one(&db)
                .await
                .expect("saved profile");
        assert_eq!(saved_name, "Established Name");
        let new_device_id =
            Uuid::parse_str(completed["device"]["id"].as_str().expect("new device ID"))
                .expect("new device UUID");
        let (source, approver_kind, approver_id, status): (String, String, Uuid, String) =
            sqlx::query_as(
                "SELECT approval_source,approved_by_principal_kind,
                        approved_by_principal_id,status
                   FROM company_device_authorizations
                  WHERE membership_id=$1 AND device_id=$2",
            )
            .bind(membership_id)
            .bind(new_device_id)
            .fetch_one(&db)
            .await
            .expect("new device authorized for active membership");
        assert_eq!(source, "email_signin");
        assert_eq!(approver_kind, "verified_email_identity");
        assert_eq!(approver_id, known_id);
        assert_eq!(status, "active");
        let old_status: String =
            sqlx::query_scalar("SELECT status FROM company_device_authorizations WHERE id=$1")
                .bind(old_authorization_id)
                .fetch_one(&db)
                .await
                .expect("old authorization state");
        assert_eq!(
            old_status, "revoked",
            "email sign-in must not revive old devices"
        );
        for table in ["governance_events", "human_access_events"] {
            let count: i64 = sqlx::query_scalar(&format!(
                "SELECT count(*) FROM {table} WHERE company_id=$1
                 AND action=$2 AND subject_type='device_authorization'",
            ))
            .bind(company_id)
            .bind(if table == "governance_events" {
                "human_email_signin_device_authorized"
            } else {
                "email_signin_device_authorized"
            })
            .fetch_one(&db)
            .await
            .expect("authorization receipt");
            assert_eq!(count, 1, "one {table} receipt per company grant");
        }

        let (failed, failed_link) = issue(&db, "undelivered@example.test", false).await;
        assert_eq!(
            status_state(
                &db,
                request_id(&failed),
                failed["client_secret"].as_str().expect("client secret"),
            )
            .await
            .expect("failed delivery public status"),
            "pending"
        );
        assert!(!verify_token(&db, &token_from_link(&failed_link))
            .await
            .expect("undelivered link cannot verify"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn completion_refuses_more_than_one_hundred_company_grants_atomically(db: PgPool) {
        let identity_id: Uuid = sqlx::query_scalar(
            "INSERT INTO human_identities(display_name,normalized_email,email_verified_at)
             VALUES('Many companies','many@example.test',clock_timestamp()) RETURNING id",
        )
        .fetch_one(&db)
        .await
        .expect("verified identity");
        sqlx::query(
            "WITH created AS (
                 INSERT INTO companies(slug,display_name)
                 SELECT 'email-signin-cap-' || n::text,
                        'Email sign-in capacity ' || n::text
                   FROM generate_series(1,101) n
                 RETURNING id
             ), owners AS (
                 INSERT INTO company_agents(company_id,name,role,status)
                 SELECT id,'owner','owner','active' FROM created
                 RETURNING company_id,id
             )
             INSERT INTO company_human_memberships(
                 company_id,human_identity_id,role,
                 approved_by_principal_kind,approved_by_principal_id)
             SELECT company_id,$1,'member','company_agent',id FROM owners",
        )
        .bind(identity_id)
        .execute(&db)
        .await
        .expect("101 active memberships");
        let (started, link) = issue(&db, "many@example.test", true).await;
        assert!(verify_token(&db, &token_from_link(&link))
            .await
            .expect("verified email link"));
        let refusal = complete_device(&db, complete_body(&started, 11, "Ignored Name"))
            .await
            .expect_err("completion must reject more than 100 grants");
        assert_eq!(refusal.0, StatusCode::CONFLICT);
        let device_count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM human_devices WHERE human_identity_id=$1")
                .bind(identity_id)
                .fetch_one(&db)
                .await
                .expect("device count");
        assert_eq!(
            device_count, 0,
            "capacity refusal must roll back device creation"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn issue_capacity_is_bounded_per_address(db: PgPool) {
        for _ in 0..3 {
            issue(&db, "bounded@example.test", true).await;
        }
        let refused = start_with_sender(
            &db,
            "bounded@example.test",
            "https://console.example/",
            |_, _| std::future::ready(Ok(())),
        )
        .await
        .expect_err("fourth active intent should be refused");
        assert_eq!(refused.0, StatusCode::TOO_MANY_REQUESTS);
    }
}
