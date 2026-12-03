//! Daemon capability auth for `/runtime/daemons/*`.
//!
//! Bead `hsm-verified-local-identity-ledger-convergence-tbh.1.2.5.5`.
//!
//! # What changed and why
//!
//! This used to be shared-bearer auth returning `Ok(())`. Three things were
//! wrong with that, and all three are the same mistake — authority that is not
//! bound to an identity:
//!
//! 1. It fell back to `HSM_COMPANY_API_BEARER_TOKEN` / `HSM_COMPANY_API_TOKEN`,
//!    so the Company API **transport** bearer authorized daemon lifecycle.
//! 2. The environment-token path matched for **any** company.
//! 3. It returned no identity, so handlers trusted the `device_id` and
//!    `agent_ref` in the request — a caller could name itself.
//!
//! A daemon credential is now bound to exactly one
//! `(company_id, device_id, agent_ref)`, and [`authenticate_daemon`] returns
//! that identity. Handlers compare the request's labels to it and refuse a
//! mismatch rather than rewriting it.
//!
//! **Operator note:** this is intentionally breaking. A deployment that drove
//! daemons with the shared API bearer, or with a `company_credentials`
//! `daemon_token` row, must mint rows in `runtime_daemon_credentials` instead —
//! that older row was company-bound but not identity-bound, which is exactly
//! what this bead removes as mutation authority. There is deliberately no
//! environment escape hatch and no no-auth bypass.

use axum::{
    http::{header::HeaderMap, StatusCode},
    Json,
};
use serde_json::json;
use uuid::Uuid;

use crate::console::ConsoleState;

/// The daemon service credential travels in its own header, exactly as the
/// principal token does (`x-hsm-principal-token`).
///
/// It cannot ride in `Authorization`. Every `/api/company/*` route is wrapped by
/// `require_company_api_transport`, which reads the `Authorization` bearer and
/// requires it to equal the configured Company API transport token. If the
/// daemon credential were also read from `Authorization`, the two gates would
/// demand different values from one header and no request could satisfy both:
/// sending the transport token fails daemon auth, and sending the credential
/// fails transport admission. That made register/heartbeat/deregister
/// unreachable — every call answered 401 even with a valid, active credential
/// row. A separate header lets transport and capability admission compose
/// instead of contend.
pub const DAEMON_CREDENTIAL_HEADER: &str = "x-hsm-daemon-credential";

fn credential_from_headers(headers: &HeaderMap) -> Option<String> {
    headers
        .get(DAEMON_CREDENTIAL_HEADER)
        .and_then(|h| h.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

/// SHA-256 of a presented secret, hex encoded.
///
/// Credentials are stored hashed so a leaked table yields no usable token.
fn token_digest(token: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    format!("{:x}", hasher.finalize())
}

/// The service identity a daemon credential speaks for.
///
/// Read off the credential row, never out of the request: the whole point of
/// this type is that a caller cannot name itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DaemonIdentity {
    pub credential_id: Uuid,
    pub company_id: Uuid,
    pub device_id: String,
    pub agent_ref: String,
}

impl DaemonIdentity {
    /// Whether a request naming `device_id`/`agent_ref` matches this identity.
    ///
    /// A mismatch is a forgery attempt, not a correction: the credential is
    /// authoritative, so the request is refused rather than silently rewritten
    /// to the true identity.
    #[must_use]
    pub fn matches_request(&self, device_id: &str, agent_ref: &str) -> bool {
        self.device_id == device_id.trim() && self.agent_ref == agent_ref.trim()
    }
}

/// One daemon credential row, as stored.
#[derive(sqlx::FromRow)]
struct DaemonCredentialRow {
    id: Uuid,
    device_id: String,
    agent_ref: String,
}

fn unauthorized() -> (StatusCode, Json<serde_json::Value>) {
    // One message for every failure mode. Distinguishing "no such credential"
    // from "wrong company" from "revoked" would let an unauthenticated caller
    // enumerate which daemons exist.
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({ "error": "valid daemon credential required" })),
    )
}

/// Authenticate a daemon mutation and derive its service identity.
///
/// This is deliberately NOT the Company API transport bearer. Daemon
/// register/heartbeat/deregister spawn and retire runtime identity, so they
/// authenticate with a capability credential bound to one
/// `(company_id, device_id, agent_ref)`; the shared transport bearer no longer
/// authorizes them, and neither does any environment variable.
///
/// # Errors
///
/// A uniform 401 for a missing, unknown, foreign-company, expired, or revoked
/// credential.
pub async fn authenticate_daemon(
    headers: &HeaderMap,
    company_id: Uuid,
    st: &ConsoleState,
) -> Result<DaemonIdentity, (StatusCode, Json<serde_json::Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db_error());
    };
    let mut tx = pool.begin().await.map_err(backend_error)?;
    let identity = authenticate_daemon_tx(&mut tx, headers, company_id).await?;
    tx.commit().await.map_err(backend_error)?;
    Ok(identity)
}

/// Transaction-owned daemon authentication for lifecycle mutations.
///
/// The credential liveness check and `last_used_at` update acquire the
/// credential row lock in the caller's transaction. Rotation or revocation
/// therefore cannot commit between authentication and the daemon DML/receipt:
/// either revocation wins first and this returns 401, or this authenticated
/// lifecycle mutation commits before revocation proceeds.
pub async fn authenticate_daemon_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    headers: &HeaderMap,
    company_id: Uuid,
) -> Result<DaemonIdentity, (StatusCode, Json<serde_json::Value>)> {
    let presented = credential_from_headers(headers).ok_or_else(unauthorized)?;

    // Scoping the lookup by company_id is what makes a credential minted for
    // another company fail closed here rather than authenticate and be caught
    // by some later check that a new route might forget.
    let row = sqlx::query_as::<_, DaemonCredentialRow>(
        r#"UPDATE runtime_daemon_credentials
              SET last_used_at = clock_timestamp()
            WHERE company_id = $1 AND token_sha256 = $2
              AND status = 'active'
              AND (expires_at IS NULL OR expires_at > clock_timestamp())
        RETURNING id, device_id, agent_ref"#,
    )
    .bind(company_id)
    .bind(token_digest(&presented))
    .fetch_optional(&mut **tx)
    .await
    .map_err(backend_error)?;

    let Some(row) = row else {
        return Err(unauthorized());
    };

    Ok(DaemonIdentity {
        credential_id: row.id,
        company_id,
        device_id: row.device_id,
        agent_ref: row.agent_ref,
    })
}

fn backend_error(error: sqlx::Error) -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": format!("daemon credential store failed: {error}") })),
    )
}

fn no_db_error() -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(json!({ "error": "company database unavailable" })),
    )
}

// ── Provisioning ─────────────────────────────────────────────────────────────
//
// Enforcement without provisioning is an outage, not a security posture: with
// no way to mint a credential, `authenticate_daemon` refuses every daemon
// forever and the only remedy is hand-written SQL. These are the operator-side
// half, driven by `src/bin/hsm_daemon_credential.rs`.
//
// There is deliberately no HTTP route for this. Minting a service identity is
// an operator act whose authority is shell + database access — the same bar
// that already provisions a company. An admin endpoint would add a mutation
// route whose own authority would then need answering, which is the regress
// this bead exists to end.

/// Why provisioning refused.
#[derive(Debug)]
pub enum ProvisionError {
    /// An ACTIVE credential already names this identity. Rotating it would cut
    /// off a running daemon, so it has to be asked for explicitly.
    IdentityAlreadyProvisioned,
    /// No credential names this identity.
    NotFound,
    Backend(String),
}

impl std::fmt::Display for ProvisionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::IdentityAlreadyProvisioned => write!(
                f,
                "an active credential already exists for this identity; pass --rotate to replace \
                 it (the running daemon's current token stops working immediately)"
            ),
            Self::NotFound => write!(f, "no credential for that identity"),
            Self::Backend(error) => write!(f, "credential store unavailable: {error}"),
        }
    }
}

impl std::error::Error for ProvisionError {}

/// A freshly minted secret. The plaintext exists only in this value.
///
/// Only the digest is persisted, so this is the one and only chance to capture
/// the token — there is deliberately no way to read it back.
#[derive(Debug)]
pub struct MintedCredential {
    pub credential_id: Uuid,
    pub token: String,
    /// True when this replaced an existing credential rather than creating one.
    pub rotated: bool,
}

/// Generates a 256-bit token, hex encoded.
fn generate_token() -> String {
    use rand::RngCore;
    let mut bytes = [0_u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Mints a credential for one `(company_id, device_id, agent_ref)` identity.
///
/// A REVOKED row is always replaceable — it authorises nobody, so reusing its
/// identity slot cuts off no one. An ACTIVE row requires `rotate`, because
/// replacing it silently invalidates a daemon that is working right now.
///
/// # Errors
///
/// [`ProvisionError::IdentityAlreadyProvisioned`] when an active credential
/// exists and `rotate` is false; [`ProvisionError::Backend`] on failure.
pub async fn mint_daemon_credential(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    device_id: &str,
    agent_ref: &str,
    expires_at: Option<chrono::DateTime<chrono::Utc>>,
    rotate: bool,
) -> Result<MintedCredential, ProvisionError> {
    let device_id = device_id.trim();
    let agent_ref = agent_ref.trim();
    let token = generate_token();

    // One transaction so the "is it already provisioned?" check and the write
    // cannot interleave with a concurrent mint for the same identity.
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| ProvisionError::Backend(error.to_string()))?;

    let existing: Option<(Uuid, String)> = sqlx::query_as(
        r#"SELECT id, status FROM runtime_daemon_credentials
            WHERE company_id=$1 AND device_id=$2 AND agent_ref=$3
            FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(device_id)
    .bind(agent_ref)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| ProvisionError::Backend(error.to_string()))?;

    let rotated = match existing {
        Some((_, ref status)) if status == "active" && !rotate => {
            return Err(ProvisionError::IdentityAlreadyProvisioned);
        }
        Some(_) => true,
        None => false,
    };

    let credential_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO runtime_daemon_credentials
               (company_id, device_id, agent_ref, token_sha256, status, expires_at, revoked_at)
           VALUES ($1,$2,$3,$4,'active',$5,NULL)
           ON CONFLICT (company_id, device_id, agent_ref) DO UPDATE
               SET token_sha256 = EXCLUDED.token_sha256,
                   status       = 'active',
                   revoked_at   = NULL,
                   expires_at   = EXCLUDED.expires_at,
                   created_at   = now(),
                   last_used_at = NULL
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(device_id)
    .bind(agent_ref)
    .bind(token_digest(&token))
    .bind(expires_at)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| ProvisionError::Backend(error.to_string()))?;

    tx.commit()
        .await
        .map_err(|error| ProvisionError::Backend(error.to_string()))?;

    Ok(MintedCredential {
        credential_id,
        token,
        rotated,
    })
}

/// Revokes the credential naming this identity.
///
/// Idempotent by design: revoking an already-revoked credential succeeds, so an
/// operator reacting to a suspected leak never has to reason about whether an
/// earlier attempt landed.
///
/// # Errors
///
/// [`ProvisionError::NotFound`] when no credential names the identity.
pub async fn revoke_daemon_credential(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    device_id: &str,
    agent_ref: &str,
) -> Result<Uuid, ProvisionError> {
    let revoked: Option<Uuid> = sqlx::query_scalar(
        r#"UPDATE runtime_daemon_credentials
              SET status='revoked',
                  revoked_at = COALESCE(revoked_at, now())
            WHERE company_id=$1 AND device_id=$2 AND agent_ref=$3
        RETURNING id"#,
    )
    .bind(company_id)
    .bind(device_id.trim())
    .bind(agent_ref.trim())
    .fetch_optional(pool)
    .await
    .map_err(|error| ProvisionError::Backend(error.to_string()))?;
    revoked.ok_or(ProvisionError::NotFound)
}

/// One credential's operator-visible metadata. Never includes the digest.
#[derive(Debug, sqlx::FromRow)]
pub struct DaemonCredentialSummary {
    pub device_id: String,
    pub agent_ref: String,
    pub status: String,
    pub expires_at: Option<chrono::DateTime<chrono::Utc>>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub last_used_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// Lists a company's daemon credentials.
///
/// # Errors
///
/// [`ProvisionError::Backend`] when the query fails.
pub async fn list_daemon_credentials(
    pool: &sqlx::PgPool,
    company_id: Uuid,
) -> Result<Vec<DaemonCredentialSummary>, ProvisionError> {
    sqlx::query_as::<_, DaemonCredentialSummary>(
        r#"SELECT device_id, agent_ref, status, expires_at, created_at, last_used_at
             FROM runtime_daemon_credentials
            WHERE company_id=$1
            ORDER BY device_id, agent_ref"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|error| ProvisionError::Backend(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn seed_company(pool: &sqlx::PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    async fn mint_credential(
        pool: &sqlx::PgPool,
        company_id: Uuid,
        device_id: &str,
        agent_ref: &str,
        token: &str,
        status: &str,
        expires_at: Option<chrono::DateTime<chrono::Utc>>,
    ) {
        sqlx::query(
            r#"INSERT INTO runtime_daemon_credentials
                   (company_id, device_id, agent_ref, token_sha256, status, expires_at, revoked_at)
               VALUES ($1,$2,$3,$4,$5,$6, CASE WHEN $5='revoked' THEN now() ELSE NULL END)"#,
        )
        .bind(company_id)
        .bind(device_id)
        .bind(agent_ref)
        .bind(token_digest(token))
        .bind(status)
        .bind(expires_at)
        .execute(pool)
        .await
        .unwrap();
    }

    /// The credential rides in its own header, not `Authorization` — see
    /// `DAEMON_CREDENTIAL_HEADER`. A test that put it in `Authorization` would
    /// pass while the real route stayed unreachable behind transport admission.
    fn bearer(token: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(DAEMON_CREDENTIAL_HEADER, token.parse().unwrap());
        headers
    }

    /// A credential presented the old way — in `Authorization` — must NOT
    /// authenticate, because that header belongs to transport admission.
    fn authorization_bearer(token: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            axum::http::header::AUTHORIZATION,
            format!("Bearer {token}").parse().unwrap(),
        );
        headers
    }

    // ── Provisioning ─────────────────────────────────────────────────────────

    /// Resolves a token the way `authenticate_daemon` does, minus the HTTP
    /// layer, so a minted credential is proven to actually authenticate rather
    /// than merely to have been written.
    async fn resolve(pool: &sqlx::PgPool, company_id: Uuid, token: &str) -> Option<DaemonIdentity> {
        let row: Option<(
            Uuid,
            String,
            String,
            String,
            Option<chrono::DateTime<chrono::Utc>>,
        )> = sqlx::query_as(
            r#"SELECT id, device_id, agent_ref, status, expires_at
                     FROM runtime_daemon_credentials
                    WHERE company_id=$1 AND token_sha256=$2"#,
        )
        .bind(company_id)
        .bind(token_digest(token))
        .fetch_optional(pool)
        .await
        .unwrap();
        let (id, device_id, agent_ref, status, expires_at) = row?;
        let usable = status == "active" && expires_at.is_none_or(|at| at > chrono::Utc::now());
        usable.then_some(DaemonIdentity {
            credential_id: id,
            company_id,
            device_id,
            agent_ref,
        })
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_minted_credential_authenticates_as_exactly_its_identity(pool: sqlx::PgPool) {
        // The gap this closes: before provisioning existed, enforcement refused
        // every daemon forever because nothing could mint a credential.
        let company_id = seed_company(&pool, "daemon-mint-roundtrip").await;
        let minted = mint_daemon_credential(&pool, company_id, "device-a", "agent-a", None, false)
            .await
            .expect("mint");
        assert!(!minted.rotated, "a first mint creates rather than rotates");
        assert_eq!(minted.token.len(), 64, "256 bits, hex encoded");

        let identity = resolve(&pool, company_id, &minted.token)
            .await
            .expect("minted token must authenticate");
        assert_eq!(identity.device_id, "device-a");
        assert_eq!(identity.agent_ref, "agent-a");
        assert_eq!(identity.credential_id, minted.credential_id);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn the_plaintext_token_is_never_stored(pool: sqlx::PgPool) {
        let company_id = seed_company(&pool, "daemon-mint-digest-only").await;
        let minted = mint_daemon_credential(&pool, company_id, "device-b", "agent-b", None, false)
            .await
            .expect("mint");
        let stored: String =
            sqlx::query_scalar("SELECT token_sha256 FROM runtime_daemon_credentials WHERE id=$1")
                .bind(minted.credential_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_ne!(stored, minted.token, "the row must not hold the secret");
        assert_eq!(stored, token_digest(&minted.token));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn minting_over_a_live_daemon_requires_an_explicit_rotate(pool: sqlx::PgPool) {
        // Silently replacing an active credential cuts off a daemon that is
        // working right now, so it must be asked for.
        let company_id = seed_company(&pool, "daemon-mint-rotate-guard").await;
        let first = mint_daemon_credential(&pool, company_id, "device-c", "agent-c", None, false)
            .await
            .expect("first mint");

        let refused =
            mint_daemon_credential(&pool, company_id, "device-c", "agent-c", None, false).await;
        assert!(
            matches!(refused, Err(ProvisionError::IdentityAlreadyProvisioned)),
            "a second mint without --rotate must refuse"
        );
        assert!(
            resolve(&pool, company_id, &first.token).await.is_some(),
            "the refused mint must leave the live token working"
        );

        let rotated = mint_daemon_credential(&pool, company_id, "device-c", "agent-c", None, true)
            .await
            .expect("rotate");
        assert!(rotated.rotated);
        assert!(
            resolve(&pool, company_id, &first.token).await.is_none(),
            "rotation must invalidate the old token"
        );
        assert!(resolve(&pool, company_id, &rotated.token).await.is_some());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn revoking_stops_authentication_and_frees_the_identity(pool: sqlx::PgPool) {
        // Revocation must be idempotent (an operator reacting to a suspected
        // leak should never have to reason about whether the first attempt
        // landed) and must not strand the identity slot.
        let company_id = seed_company(&pool, "daemon-revoke-then-remint").await;
        let leaked = mint_daemon_credential(&pool, company_id, "device-d", "agent-d", None, false)
            .await
            .expect("mint");
        revoke_daemon_credential(&pool, company_id, "device-d", "agent-d")
            .await
            .expect("revoke");
        assert!(resolve(&pool, company_id, &leaked.token).await.is_none());
        revoke_daemon_credential(&pool, company_id, "device-d", "agent-d")
            .await
            .expect("revoking twice is not an error");

        // A revoked row authorises nobody, so re-minting over it needs no
        // --rotate: there is no live daemon to cut off.
        let replacement =
            mint_daemon_credential(&pool, company_id, "device-d", "agent-d", None, false)
                .await
                .expect("re-mint over a revoked credential");
        assert!(resolve(&pool, company_id, &replacement.token)
            .await
            .is_some());
        assert!(resolve(&pool, company_id, &leaked.token).await.is_none());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn minted_credentials_do_not_cross_companies(pool: sqlx::PgPool) {
        let owner = seed_company(&pool, "daemon-mint-owner").await;
        let other = seed_company(&pool, "daemon-mint-other").await;
        let minted = mint_daemon_credential(&pool, owner, "device-e", "agent-e", None, false)
            .await
            .expect("mint");
        assert!(resolve(&pool, owner, &minted.token).await.is_some());
        assert!(
            resolve(&pool, other, &minted.token).await.is_none(),
            "a credential minted for one company must not authenticate against another"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn listing_shows_status_without_leaking_the_digest(pool: sqlx::PgPool) {
        let company_id = seed_company(&pool, "daemon-list").await;
        mint_daemon_credential(&pool, company_id, "device-f", "agent-f", None, false)
            .await
            .expect("mint");
        mint_daemon_credential(&pool, company_id, "device-g", "agent-g", None, false)
            .await
            .expect("mint");
        revoke_daemon_credential(&pool, company_id, "device-g", "agent-g")
            .await
            .expect("revoke");

        let listed = list_daemon_credentials(&pool, company_id)
            .await
            .expect("list");
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].device_id, "device-f");
        assert_eq!(listed[0].status, "active");
        assert_eq!(listed[1].status, "revoked");
        // The summary type has no digest field at all, so an operator listing
        // cannot become a credential dump.
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn revoking_an_unknown_identity_is_reported_not_silently_ignored(pool: sqlx::PgPool) {
        let company_id = seed_company(&pool, "daemon-revoke-unknown").await;
        assert!(matches!(
            revoke_daemon_credential(&pool, company_id, "nope", "nope").await,
            Err(ProvisionError::NotFound)
        ));
    }

    /// The auth decision without a ConsoleState: the same query the handler
    /// path runs, so the failure modes below are the real ones.
    async fn authenticate(
        pool: &sqlx::PgPool,
        headers: &HeaderMap,
        company_id: Uuid,
    ) -> Result<DaemonIdentity, StatusCode> {
        let presented = credential_from_headers(headers).ok_or(StatusCode::UNAUTHORIZED)?;
        let row = sqlx::query_as::<_, DaemonCredentialRow>(
            r#"SELECT id, device_id, agent_ref
                 FROM runtime_daemon_credentials
                WHERE company_id = $1 AND token_sha256 = $2
                  AND status = 'active'
                  AND (expires_at IS NULL OR expires_at > clock_timestamp())"#,
        )
        .bind(company_id)
        .bind(token_digest(&presented))
        .fetch_optional(pool)
        .await
        .unwrap();
        let Some(row) = row else {
            return Err(StatusCode::UNAUTHORIZED);
        };
        Ok(DaemonIdentity {
            credential_id: row.id,
            company_id,
            device_id: row.device_id,
            agent_ref: row.agent_ref,
        })
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_shared_company_api_bearer_no_longer_authenticates_a_daemon(pool: sqlx::PgPool) {
        // The central defect: env_daemon_token() used to fall through to
        // HSM_COMPANY_API_BEARER_TOKEN / HSM_COMPANY_API_TOKEN, so anything
        // holding the transport bearer could drive daemon lifecycle. Daemon
        // capability is now its own credential and no env var grants it.
        let company_id = seed_company(&pool, "daemon-shared-bearer").await;
        for shared in ["company-api-bearer", "company-api-token", "anything-else"] {
            assert_eq!(
                authenticate(&pool, &bearer(shared), company_id)
                    .await
                    .unwrap_err(),
                StatusCode::UNAUTHORIZED,
                "shared transport bearer must not authenticate a daemon"
            );
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_credential_in_the_authorization_header_does_not_authenticate(pool: sqlx::PgPool) {
        // Regression for a defect that made this whole lane unreachable. Daemon
        // auth originally read the `Authorization` bearer — the same header
        // `require_company_api_transport` reads and requires to equal the
        // Company API transport token. Two gates demanded different values from
        // one header, so register/heartbeat/deregister answered 401 for every
        // caller, including one holding a valid active credential. Proven live
        // against a running console before the fix: all five probes 401,
        // including the correct credential. The credential now has its own
        // header and must not be honoured in `Authorization`.
        let company_id = seed_company(&pool, "daemon-authorization-header").await;
        let minted = mint_daemon_credential(&pool, company_id, "device-h", "agent-h", None, false)
            .await
            .expect("mint");

        assert_eq!(
            authenticate(&pool, &authorization_bearer(&minted.token), company_id)
                .await
                .unwrap_err(),
            StatusCode::UNAUTHORIZED,
            "a credential presented in Authorization must not authenticate: that \
             header belongs to transport admission"
        );

        let identity = authenticate(&pool, &bearer(&minted.token), company_id)
            .await
            .expect("the same credential must authenticate in its own header");
        assert_eq!(identity.device_id, "device-h");
        assert_eq!(identity.agent_ref, "agent-h");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_credential_is_bound_to_its_company(pool: sqlx::PgPool) {
        let owner = seed_company(&pool, "daemon-owner-company").await;
        let other = seed_company(&pool, "daemon-other-company").await;
        mint_credential(
            &pool, owner, "device-1", "agent-1", "secret-1", "active", None,
        )
        .await;

        assert!(authenticate(&pool, &bearer("secret-1"), owner)
            .await
            .is_ok());
        assert_eq!(
            authenticate(&pool, &bearer("secret-1"), other)
                .await
                .unwrap_err(),
            StatusCode::UNAUTHORIZED,
            "a credential minted for one company must fail closed against another"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn identity_is_read_off_the_credential_not_the_request(pool: sqlx::PgPool) {
        let company_id = seed_company(&pool, "daemon-derived-identity").await;
        mint_credential(
            &pool,
            company_id,
            "device-real",
            "agent-real",
            "secret-2",
            "active",
            None,
        )
        .await;

        let identity = authenticate(&pool, &bearer("secret-2"), company_id)
            .await
            .unwrap();
        assert_eq!(identity.device_id, "device-real");
        assert_eq!(identity.agent_ref, "agent-real");
        // A request claiming another daemon is refused, not silently rewritten.
        assert!(identity.matches_request("device-real", "agent-real"));
        assert!(!identity.matches_request("device-real", "agent-forged"));
        assert!(!identity.matches_request("device-forged", "agent-real"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn expired_and_revoked_credentials_fail_closed(pool: sqlx::PgPool) {
        let company_id = seed_company(&pool, "daemon-expired-revoked").await;
        mint_credential(
            &pool,
            company_id,
            "device-exp",
            "agent-exp",
            "secret-expired",
            "active",
            Some(chrono::Utc::now() - chrono::Duration::seconds(1)),
        )
        .await;
        mint_credential(
            &pool,
            company_id,
            "device-rev",
            "agent-rev",
            "secret-revoked",
            "revoked",
            None,
        )
        .await;

        for token in ["secret-expired", "secret-revoked"] {
            assert_eq!(
                authenticate(&pool, &bearer(token), company_id)
                    .await
                    .unwrap_err(),
                StatusCode::UNAUTHORIZED,
                "{token} must not authenticate"
            );
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn the_stored_secret_is_a_digest_not_the_token(pool: sqlx::PgPool) {
        // A leaked credential table must not yield usable tokens.
        let company_id = seed_company(&pool, "daemon-digest-only").await;
        mint_credential(
            &pool,
            company_id,
            "device-d",
            "agent-d",
            "plaintext-secret",
            "active",
            None,
        )
        .await;
        let stored: String = sqlx::query_scalar(
            "SELECT token_sha256 FROM runtime_daemon_credentials WHERE company_id=$1",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_ne!(stored, "plaintext-secret");
        assert_eq!(stored, token_digest("plaintext-secret"));
        assert_eq!(stored.len(), 64, "hex sha256");
    }

    // The former `database_daemon_token_decrypts_the_company_bound_envelope`
    // test was removed with the code it covered: the `company_credentials`
    // `daemon_token` lookup is no longer a daemon authority path, because that
    // row is company-bound but NOT identity-bound. The envelope
    // encrypt/decrypt helpers it exercised are `workspace_catalog`'s own and
    // are covered there.
}
