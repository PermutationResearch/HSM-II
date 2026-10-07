//! Direct desktop OAuth. The browser only receives provider consent; credentials
//! and PKCE stay here and completed accounts use the canonical governed vault.
//!
//! Pending grants are deliberately ephemeral and local to this router instance.
//! A restart cancels them; multi-replica deployments must route a handshake to
//! one instance. No pending authorization is a second connector account ledger.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::{
    extract::{Extension, Path, RawQuery, State},
    http::{HeaderMap, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use chrono::Utc;
use rand::{rngs::OsRng, RngCore};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::http_api::VerifiedMutationAdmission;
use super::{db_err, no_db, verify_company};
use crate::console::ConsoleState;

mod providers;
mod server_callback;
pub(crate) use server_callback::public_path as public_callback_path;

const TTL: Duration = Duration::from_secs(600);
const MAX_PROVIDER_BYTES: usize = 64 * 1024;
#[cfg(test)]
const GOOGLE_TOKEN: &str = "https://oauth2.googleapis.com/token";
type ApiError = (StatusCode, Json<Value>);
type ApiResult = Result<Json<Value>, ApiError>;
type PendingSessions = Arc<Mutex<session_core::Sessions<PendingGrant, Value>>>;

pub(super) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/connectors/oauth/callback/:provider",
            get(server_callback::receive),
        )
        .route(
            "/api/company/companies/:company_id/connectors/oauth/:connector_key",
            get(oauth_setup),
        )
        .route(
            "/api/company/companies/:company_id/connectors/oauth/:connector_key/start",
            post(start_oauth),
        )
        .route(
            "/api/company/companies/:company_id/connectors/oauth/:connector_key/complete",
            post(complete_oauth),
        )
        .route(
            "/api/company/companies/:company_id/connectors/oauth/:connector_key/cancel",
            post(cancel_oauth),
        )
        .layer(Extension(Arc::new(Mutex::new(session_core::Sessions::<
            PendingGrant,
            Value,
        >::new(128, 8)))))
}

fn failure(status: StatusCode, code: &str, message: &str) -> ApiError {
    (
        status,
        Json(json!({"error": code, "code": code, "message": message})),
    )
}

// Keep this state/redirect core dependency-free so it can be exercised without
// linking the full runtime or starting a database/provider during local review.
mod session_core {
    use std::collections::HashMap;
    use std::time::Instant;

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub(super) struct Binding {
        pub company: String,
        pub principal: String,
        pub connector: String,
    }

    struct Session<T, R> {
        binding: Binding,
        state: String,
        deadline: Instant,
        value: Option<T>,
        saved: Option<R>,
    }

    #[derive(Debug, PartialEq, Eq)]
    pub(super) enum SessionError {
        Missing,
        StateMismatch,
        Capacity,
    }

    pub(super) struct Sessions<T, R = ()> {
        entries: HashMap<String, Session<T, R>>,
        capacity: usize,
        per_principal: usize,
    }

    impl<T, R: Clone> Sessions<T, R> {
        pub fn pending_mut(
            &mut self,
            id: &str,
            binding: &Binding,
            state: &str,
            now: Instant,
        ) -> Result<&mut T, SessionError> {
            let session = self
                .entries
                .get_mut(id)
                .filter(|s| s.binding == *binding && s.deadline > now)
                .ok_or(SessionError::Missing)?;
            if !constant_time_eq(session.state.as_bytes(), state.as_bytes()) {
                return Err(SessionError::StateMismatch);
            }
            session.value.as_mut().ok_or(SessionError::Missing)
        }

        /// Callback state is an unguessable capability to deposit a result.
        /// It cannot settle an account; that still needs the bound principal.
        pub fn receive(
            &mut self,
            state: &str,
            now: Instant,
            receive: impl FnOnce(&mut T) -> bool,
        ) -> bool {
            let Some(session) = self
                .entries
                .values_mut()
                .find(|s| constant_time_eq(s.state.as_bytes(), state.as_bytes()) && s.deadline > now)
            else {
                return false;
            };
            session.value.as_mut().is_some_and(receive)
        }

        pub fn new(capacity: usize, per_principal: usize) -> Self {
            Self {
                entries: HashMap::new(),
                capacity,
                per_principal,
            }
        }

        pub fn insert(
            &mut self,
            id: String,
            binding: Binding,
            state: String,
            deadline: Instant,
            value: T,
            now: Instant,
        ) -> Result<(), SessionError> {
            self.entries.retain(|_, session| session.deadline > now);
            if self.entries.len() >= self.capacity {
                self.entries.retain(|_, session| session.saved.is_none());
            }
            let owned = self
                .entries
                .values()
                .filter(|s| {
                    s.saved.is_none()
                        && s.binding.company == binding.company
                        && s.binding.principal == binding.principal
                })
                .count();
            if self.entries.len() >= self.capacity
                || owned >= self.per_principal
                || self.entries.contains_key(&id)
                || deadline <= now
            {
                return Err(SessionError::Capacity);
            }
            self.entries.insert(
                id,
                Session {
                    binding,
                    state,
                    deadline,
                    value: Some(value),
                    saved: None,
                },
            );
            Ok(())
        }

        /// The caller holds one mutex across validation and claiming. A wrong
        /// identity/state cannot consume another principal's pending request.
        pub fn take(
            &mut self,
            id: &str,
            binding: &Binding,
            state: Option<&str>,
            now: Instant,
        ) -> Result<T, SessionError> {
            self.entries.retain(|_, session| session.deadline > now);
            let session = self
                .entries
                .get_mut(id)
                .filter(|s| &s.binding == binding)
                .ok_or(SessionError::Missing)?;
            if let Some(state) = state {
                if !constant_time_eq(state.as_bytes(), session.state.as_bytes()) {
                    return Err(SessionError::StateMismatch);
                }
            }
            let value = session.value.take().ok_or(SessionError::Missing)?;
            if state.is_none() {
                self.entries.remove(id);
            }
            Ok(value)
        }

        /// Only a successful canonical save is replayable, with the same
        /// identity and state. Claimed sessions remain uncancellable.
        pub fn saved(
            &mut self,
            id: &str,
            binding: &Binding,
            state: &str,
            now: Instant,
        ) -> Result<Option<R>, SessionError> {
            self.entries.retain(|_, session| session.deadline > now);
            let session = self
                .entries
                .get(id)
                .filter(|s| &s.binding == binding)
                .ok_or(SessionError::Missing)?;
            if !constant_time_eq(state.as_bytes(), session.state.as_bytes()) {
                return Err(SessionError::StateMismatch);
            }
            Ok(session.saved.clone())
        }

        pub fn settle(&mut self, id: &str, binding: &Binding, saved: R) {
            if let Some(session) = self
                .entries
                .get_mut(id)
                .filter(|s| &s.binding == binding && s.value.is_none() && s.saved.is_none())
            {
                session.saved = Some(saved);
            }
        }

        pub fn discard_failed(&mut self, id: &str, binding: &Binding) {
            if self
                .entries
                .get(id)
                .is_some_and(|s| &s.binding == binding && s.value.is_none() && s.saved.is_none())
            {
                self.entries.remove(id);
            }
        }
    }

    fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
        if a.len() != b.len() {
            return false;
        }
        a.iter().zip(b).fold(0u8, |diff, (a, b)| diff | (a ^ b)) == 0
    }

    /// Exact native callback syntax; URL parser normalization must not admit
    /// localhost aliases, credentials, fragments, encoded paths or redirects.
    pub(super) fn loopback_port(uri: &str) -> Option<u16> {
        let port = uri
            .strip_prefix("http://127.0.0.1:")?
            .strip_suffix("/connector/callback")?;
        if port.is_empty() || port.len() > 5 || !port.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let value = port.parse::<u16>().ok().filter(|port| *port > 0)?;
        (port == value.to_string()).then_some(value)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::sync::{Arc, Barrier, Mutex};
        use std::time::Duration;

        fn binding() -> Binding {
            Binding {
                company: "company-a".into(),
                principal: "principal-id-a".into(),
                connector: "gmail_business".into(),
            }
        }
        fn pending() -> (Sessions<u8>, Instant) {
            let now = Instant::now();
            let mut sessions = Sessions::new(2, 1);
            sessions
                .insert(
                    "id".into(),
                    binding(),
                    "state".into(),
                    now + Duration::from_secs(10),
                    7,
                    now,
                )
                .unwrap();
            (sessions, now)
        }

        #[test]
        fn only_exact_loopback_callback_is_accepted() {
            assert_eq!(
                loopback_port("http://127.0.0.1:49152/connector/callback"),
                Some(49152)
            );
            for uri in [
                "http://localhost:49152/connector/callback",
                "https://127.0.0.1:49152/connector/callback",
                "http://127.0.0.1:0/connector/callback",
                "http://127.0.0.1:65536/connector/callback",
                "http://127.0.0.1:01/connector/callback",
                "http://127.0.0.1:49152/connector/callback?next=evil",
                "http://127.0.0.1:49152/connector/callback#x",
                "http://127.0.0.1:49152/connector/../connector/callback",
                "http://127.0.0.1:49152@evil.example/connector/callback",
                "http://[::1]:49152/connector/callback",
            ] {
                assert_eq!(loopback_port(uri), None, "must reject {uri}");
            }
        }

        #[test]
        fn foreign_company_principal_or_connector_cannot_consume() {
            let (mut sessions, now) = pending();
            for foreign in [
                Binding {
                    company: "company-b".into(),
                    ..binding()
                },
                Binding {
                    principal: "principal-id-b".into(),
                    ..binding()
                },
                Binding {
                    connector: "google_drive".into(),
                    ..binding()
                },
            ] {
                assert_eq!(
                    sessions.take("id", &foreign, Some("state"), now),
                    Err(SessionError::Missing)
                );
            }
            assert_eq!(sessions.take("id", &binding(), Some("state"), now), Ok(7));
        }

        #[test]
        fn wrong_state_does_not_destroy_valid_callback() {
            let (mut sessions, now) = pending();
            assert_eq!(
                sessions.take("id", &binding(), Some("wrong"), now),
                Err(SessionError::StateMismatch)
            );
            assert_eq!(sessions.take("id", &binding(), Some("state"), now), Ok(7));
            assert_eq!(
                sessions.take("id", &binding(), Some("state"), now),
                Err(SessionError::Missing)
            );
        }

        #[test]
        fn expired_sessions_cannot_complete_and_free_capacity() {
            let (mut sessions, now) = pending();
            let expired = now + Duration::from_secs(10);
            assert_eq!(
                sessions.take("id", &binding(), Some("state"), expired),
                Err(SessionError::Missing)
            );
            assert_eq!(
                sessions.insert(
                    "new".into(),
                    binding(),
                    "new-state".into(),
                    expired + Duration::from_secs(1),
                    9,
                    expired
                ),
                Ok(())
            );
        }

        #[test]
        fn capacity_is_bounded_globally_and_across_connectors_per_principal() {
            let (mut sessions, now) = pending();
            let deadline = now + Duration::from_secs(10);
            assert_eq!(
                sessions.insert(
                    "second".into(),
                    Binding {
                        connector: "google_drive".into(),
                        ..binding()
                    },
                    "s".into(),
                    deadline,
                    8,
                    now
                ),
                Err(SessionError::Capacity)
            );
            let another = Binding {
                principal: "principal-b".into(),
                ..binding()
            };
            sessions
                .insert("second".into(), another, "s".into(), deadline, 8, now)
                .unwrap();
            assert_eq!(
                sessions.insert(
                    "third".into(),
                    Binding {
                        principal: "principal-c".into(),
                        ..binding()
                    },
                    "s".into(),
                    deadline,
                    8,
                    now
                ),
                Err(SessionError::Capacity)
            );
        }

        #[test]
        fn successful_completion_is_replayable_but_never_cancellable() {
            let (mut sessions, now) = pending();
            assert_eq!(sessions.saved("id", &binding(), "state", now), Ok(None));
            sessions.take("id", &binding(), Some("state"), now).unwrap();
            assert_eq!(
                sessions.take("id", &binding(), None, now),
                Err(SessionError::Missing)
            );
            sessions.settle("id", &binding(), ());
            assert_eq!(sessions.saved("id", &binding(), "state", now), Ok(Some(())));
            assert_eq!(
                sessions.saved("id", &binding(), "wrong", now),
                Err(SessionError::StateMismatch)
            );
            assert_eq!(
                sessions.take("id", &binding(), None, now),
                Err(SessionError::Missing)
            );
            sessions.discard_failed("id", &binding());
            assert_eq!(sessions.saved("id", &binding(), "state", now), Ok(Some(())));
        }

        #[test]
        fn cancel_and_complete_have_exactly_one_winner() {
            let (sessions, now) = pending();
            let sessions = Arc::new(Mutex::new(sessions));
            let barrier = Arc::new(Barrier::new(2));
            let handles = [None, Some("state")].map(|state| {
                let sessions = sessions.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    sessions.lock().unwrap().take("id", &binding(), state, now)
                })
            });
            let results = handles.map(|thread| thread.join().unwrap());
            assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
            assert_eq!(
                results
                    .iter()
                    .filter(|result| **result == Err(SessionError::Missing))
                    .count(),
                1
            );
        }
    }
}

use super::account_connectors::{connector as service, AccountConnector as Service};

// No Debug: this value is stored only in a pending grant or encrypted auth_state.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct OAuthClient {
    provider: String,
    connector_key: String,
    client_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_secret: Option<String>,
    token_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    granted_scopes: Option<Vec<String>>,
}

struct Setup {
    client: Option<OAuthClient>,
    authorization_endpoint: String,
    redirect_uri: Option<String>,
    missing: Vec<String>,
    message: Option<&'static str>,
}

fn env_value(names: &[&str]) -> Option<String> {
    names.iter().find_map(|name| {
        std::env::var(name)
            .ok()
            .filter(|value| !value.trim().is_empty())
            .map(|value| value.trim().to_string())
    })
}

fn valid_config_value(value: &str, max: usize) -> bool {
    !value.is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}

fn microsoft_tenant(value: &str) -> bool {
    matches!(value, "common" | "organizations" | "consumers")
        || Uuid::parse_str(value).is_ok_and(|id| id.to_string() == value)
}

fn provider_setup(spec: Service) -> Setup {
    let Some(provider) = providers::provider(spec.provider) else {
        return Setup {
            client: None,
            authorization_endpoint: String::new(),
            redirect_uri: None,
            missing: vec!["HSM_OAUTH_PROVIDER".into()],
            message: Some("This provider has no reviewed sign-in configuration."),
        };
    };
    let env = |suffix: &str| {
        env_value(&[
            &format!("HSM_OAUTH_{}_{suffix}", provider.env),
            &format!("{}_OAUTH_{suffix}", provider.env),
        ])
    };
    let id = env("CLIENT_ID");
    let secret = env("CLIENT_SECRET");
    let mut redirect_uri = env("REDIRECT_URI");
    let mut missing = Vec::new();
    if id
        .as_deref()
        .is_none_or(|value| !valid_config_value(value, 1024))
    {
        missing.push(format!("HSM_OAUTH_{}_CLIENT_ID", provider.env));
    }
    if (provider.secret_required && secret.is_none())
        || secret
            .as_deref()
            .is_some_and(|value| !valid_config_value(value, 8192))
    {
        missing.push(format!("HSM_OAUTH_{}_CLIENT_SECRET", provider.env));
    }
    let mut authorization_endpoint = provider.authorize.to_owned();
    let mut token_url = provider.token.to_owned();
    if spec.provider == "microsoft" {
        let tenant = env("TENANT_ID").unwrap_or_else(|| "common".into());
        if !microsoft_tenant(&tenant) {
            missing.push("HSM_OAUTH_MICROSOFT_TENANT_ID".into());
        } else {
            authorization_endpoint =
                format!("https://login.microsoftonline.com/{tenant}/oauth2/v2.0/authorize");
            token_url = format!("https://login.microsoftonline.com/{tenant}/oauth2/v2.0/token");
        }
    }
    if provider.server_callback {
        let expected = env_value(&["HSM_OAUTH_PUBLIC_BASE_URL"])
            .and_then(|base| providers::public_callback(&base, spec.provider));
        if expected.is_none() {
            missing.push("HSM_OAUTH_PUBLIC_BASE_URL".into());
        }
        if redirect_uri
            .as_ref()
            .is_some_and(|uri| Some(uri) != expected.as_ref())
        {
            missing.push(format!("HSM_OAUTH_{}_REDIRECT_URI", provider.env));
        }
        redirect_uri = expected;
    } else if redirect_uri
        .as_deref()
        .is_some_and(|uri| session_core::loopback_port(uri).is_none())
    {
        missing.push(format!("HSM_OAUTH_{}_REDIRECT_URI", provider.env));
    } else if spec.provider == "github" && redirect_uri.is_none() {
        // Match the callback registered on the OAuth app, including its port.
        missing.push("HSM_OAUTH_GITHUB_REDIRECT_URI".into());
    }
    if spec.provider == "stripe" && env("INTEGRATION_TYPE").as_deref() != Some("extension") {
        missing.push("HSM_OAUTH_STRIPE_INTEGRATION_TYPE".into());
    }
    let message = (!missing.is_empty()).then_some("Company OS needs its provider application configured once before accounts can connect. Your administrator can finish setup in Connection details.");
    let client = missing.is_empty().then(|| OAuthClient {
        provider: provider.key.into(),
        connector_key: spec.key.into(),
        client_id: id.unwrap(),
        client_secret: secret,
        token_url,
        granted_scopes: None,
    });
    Setup {
        client,
        authorization_endpoint,
        redirect_uri,
        missing,
        message,
    }
}

fn setup_url(spec: Service) -> &'static str {
    providers::provider(spec.provider)
        .map(|p| p.setup_url)
        .unwrap_or("")
}

fn vault_ready(company_id: Uuid, spec: Service) -> bool {
    let context = super::workspace_catalog::connector_secret_context(
        company_id,
        spec.account_provider,
        "oauth-readiness",
        "auth_state",
    );
    super::workspace_catalog::encrypt_credential_secret_for(&context, "oauth-vault-readiness")
        .is_ok_and(|value| value.starts_with("enc:v2:"))
}

pub(super) async fn registered_service(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    key: &str,
) -> Result<Option<Service>, ApiError> {
    let Some(spec) = service(key) else {
        return Ok(None);
    };
    let row: Result<Option<(String, String, String)>, sqlx::Error> = sqlx::query_as(
        "SELECT provider_key,auth_mode,status FROM company_mcp_connectors WHERE connector_key=$1 AND (company_id=$2 OR company_id IS NULL) ORDER BY (company_id IS NOT NULL) DESC LIMIT 1"
    ).bind(key).bind(company_id).fetch_optional(&mut **tx).await;
    match row {
        Ok(Some((provider, auth, status)))
            if provider == spec.account_provider && auth == "oauth2" && status == "available" =>
        {
            Ok(Some(spec))
        }
        // No registry row at all (e.g. a deleted platform row) is not an
        // available connector; fail closed rather than defaulting to the
        // static spec.
        Ok(_) => Ok(None),
        // Registry failures are not answered with stale mappings.
        Err(error) => Err(db_err("connector OAuth registry", error)),
    }
}

async fn oauth_setup(
    State(st): State<ConsoleState>,
    Path((company_id, key)): Path<(Uuid, String)>,
    headers: HeaderMap,
) -> ApiResult {
    let pool = st.company_db.as_ref().ok_or_else(no_db)?;
    super::http_ops::require_company_read_principal(pool, company_id, &headers).await?;
    verify_company(pool, company_id).await?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("connector OAuth setup", e))?;
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| db_err("connector OAuth setup", e))?;
    let spec = registered_service(&mut tx, company_id, &key).await?;
    tx.commit()
        .await
        .map_err(|e| db_err("connector OAuth setup", e))?;
    let Some(spec) = spec else {
        return Ok(Json(
            json!({"supported": false, "ready": false, "provider": "", "message": "Direct sign-in is not available for this connector."}),
        ));
    };
    let mut setup = provider_setup(spec);
    if !vault_ready(company_id, spec) {
        setup.missing.push("HSM_COMPANY_CREDENTIALS_KEY".into());
        setup.message =
            Some("Configure the Company OS credential vault before connecting an account.");
    }
    Ok(Json(json!({
        "supported": true, "ready": setup.missing.is_empty(), "provider": spec.provider,
        "provider_label": spec.label, "message": setup.message, "setup_env": setup.missing,
        "setup_url": setup_url(spec), "redirect_uri": setup.redirect_uri,
        "callback_mode": if providers::provider(spec.provider).is_some_and(|p| p.server_callback) { "server" } else { "loopback" },
        "scopes": requested_scopes(spec), "expires_in": TTL.as_secs(),
    })))
}

fn requested_scopes(spec: Service) -> Vec<String> {
    providers::scopes(spec.provider, spec.scopes)
}

struct PendingGrant {
    client: OAuthClient,
    redirect_uri: String,
    verifier: String,
    deadline: Instant,
    callback: Option<ProviderCallback>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProviderCallback {
    code: Option<String>,
    error: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartBody {
    redirect_uri: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CompleteBody {
    session_id: String,
    state: String,
    code: Option<String>,
    error: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CancelBody {
    session_id: String,
}

async fn authorize_oauth_mutation<'a>(
    pool: &'a sqlx::PgPool,
    company_id: Uuid,
    key: &str,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
) -> Result<
    (
        sqlx::Transaction<'a, sqlx::Postgres>,
        session_core::Binding,
        Value,
    ),
    ApiError,
> {
    admission.require_company(company_id)?;
    verify_company(pool, company_id).await?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("connector OAuth admission", e))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        headers,
        admission,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let (kind, id) =
        super::work_package_governance::principal_identity_ref_tx(&mut tx, company_id, &actor)
            .await
            .map_err(|e| db_err("connector OAuth identity", e))?
            .ok_or_else(|| {
                failure(
                    StatusCode::FORBIDDEN,
                    "connector_oauth_identity_unavailable",
                    "An unambiguous active company principal is required.",
                )
            })?;
    Ok((
        tx,
        session_core::Binding {
            company: company_id.to_string(),
            principal: format!("{kind}:{id}"),
            connector: key.to_string(),
        },
        governance,
    ))
}

fn session_error(error: session_core::SessionError) -> ApiError {
    match error {
        session_core::SessionError::Capacity => failure(
            StatusCode::TOO_MANY_REQUESTS,
            "connector_oauth_capacity",
            "Too many pending sign-ins. Cancel an existing request or wait for it to expire.",
        ),
        session_core::SessionError::Missing => failure(
            StatusCode::GONE,
            "connector_oauth_session_unavailable",
            "This sign-in expired, was cancelled, was consumed, or belongs to another principal. Start a new sign-in.",
        ),
        session_core::SessionError::StateMismatch => failure(
            StatusCode::BAD_REQUEST,
            "connector_oauth_state_mismatch",
            "The provider callback does not match this sign-in.",
        ),
    }
}

fn random_secret() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

fn authorization_url(
    setup: &Setup,
    spec: Service,
    redirect: &str,
    state: &str,
    verifier: &str,
) -> Result<String, ApiError> {
    let client = setup.client.as_ref().ok_or_else(|| {
        failure(
            StatusCode::FAILED_DEPENDENCY,
            "connector_oauth_not_ready",
            "OAuth client configuration is incomplete.",
        )
    })?;
    let mut url = url::Url::parse(&setup.authorization_endpoint).map_err(|_| {
        failure(
            StatusCode::INTERNAL_SERVER_ERROR,
            "connector_oauth_configuration_invalid",
            "Invalid provider configuration.",
        )
    })?;
    let provider = providers::provider(spec.provider).ok_or_else(|| {
        failure(
            StatusCode::BAD_REQUEST,
            "connector_oauth_unsupported",
            "Unsupported provider",
        )
    })?;
    url.query_pairs_mut().extend_pairs([
        ("client_id", client.client_id.as_str()),
        ("redirect_uri", redirect),
        ("response_type", "code"),
        ("state", state),
    ]);
    let scopes = requested_scopes(spec).join(if spec.provider == "slack" { "," } else { " " });
    if !scopes.is_empty() {
        url.query_pairs_mut().append_pair("scope", &scopes);
    }
    if provider.pkce {
        url.query_pairs_mut().extend_pairs([
            (
                "code_challenge",
                URL_SAFE_NO_PAD
                    .encode(Sha256::digest(verifier.as_bytes()))
                    .as_str(),
            ),
            ("code_challenge_method", "S256"),
        ]);
    }
    match spec.provider {
        "google" => {
            url.query_pairs_mut().extend_pairs([
                ("access_type", "offline"),
                ("prompt", "consent select_account"),
                ("include_granted_scopes", "false"),
            ]);
        }
        "microsoft" => {
            url.query_pairs_mut()
                .extend_pairs([("response_mode", "query"), ("prompt", "select_account")]);
        }
        "notion" => {
            url.query_pairs_mut().append_pair("owner", "user");
        }
        _ => {}
    }

    Ok(url.into())
}

async fn start_oauth(
    State(st): State<ConsoleState>,
    Path((company_id, key)): Path<(Uuid, String)>,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Extension(sessions): Extension<PendingSessions>,
    headers: HeaderMap,
    Json(body): Json<StartBody>,
) -> ApiResult {
    let result = async {
        let pool = st.company_db.as_ref().ok_or_else(no_db)?;
        let (mut tx, binding, governance) = authorize_oauth_mutation(pool, company_id, &key, &headers, &admission).await?;
        let spec = registered_service(&mut tx, company_id, &key).await?.ok_or_else(|| failure(StatusCode::BAD_REQUEST, "connector_oauth_unsupported", "Direct sign-in is not supported for this connector."))?;
        let setup = provider_setup(spec);
        let server_callback = providers::provider(spec.provider).is_some_and(|p| p.server_callback);
        if !server_callback && session_core::loopback_port(&body.redirect_uri).is_none() {
            return Err(failure(StatusCode::BAD_REQUEST, "connector_oauth_redirect_invalid", "redirect_uri must be http://127.0.0.1:<nonzero-port>/connector/callback."));
        }
        if setup.client.is_none() || !vault_ready(company_id, spec) {
            return Err(failure(StatusCode::FAILED_DEPENDENCY, "connector_oauth_not_ready", "Configure the registered OAuth client and Company OS credential vault before signing in."));
        }
        if setup.redirect_uri.as_ref().is_some_and(|registered| registered != &body.redirect_uri) {
            return Err(failure(StatusCode::BAD_REQUEST, "connector_oauth_redirect_not_registered", "Use the registered loopback redirect_uri returned by connector OAuth setup."));
        }
        let id = Uuid::new_v4().to_string();
        let state = random_secret();
        let verifier = random_secret();
        let url = authorization_url(&setup, spec, &body.redirect_uri, &state, &verifier)?;
        let now = Instant::now();
        let deadline = now + TTL;
        let grant = PendingGrant { client: setup.client.unwrap(), redirect_uri: body.redirect_uri, verifier, deadline, callback: None };
        super::tool_catalog::record_governed_receipt_tx(&mut tx, company_id, &admission.actor, "connector_oauth_started", "connector", &key, json!({"session_id": id, "provider": spec.provider, "connector_key": key}), &governance).await?;
        sessions.lock().map_err(|_| failure(StatusCode::SERVICE_UNAVAILABLE, "connector_oauth_unavailable", "Sign-in service is unavailable."))?.insert(id.clone(), binding.clone(), state, deadline, grant, now).map_err(session_error)?;
        if let Err(error) = tx.commit().await {
            if let Ok(mut sessions) = sessions.lock() { let _ = sessions.take(&id, &binding, None, Instant::now()); }
            return Err(db_err("connector OAuth start", error));
        }
        Ok(Json(json!({"session_id": id, "authorization_url": url, "expires_at": Utc::now() + chrono::Duration::seconds(TTL.as_secs() as i64), "provider": spec.provider})))
    }.await;
    record_refusal(&st, &admission, &key, "start", &result).await;
    result
}

async fn complete_oauth(
    State(st): State<ConsoleState>,
    Path((company_id, key)): Path<(Uuid, String)>,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Extension(sessions): Extension<PendingSessions>,
    headers: HeaderMap,
    Json(body): Json<CompleteBody>,
) -> ApiResult {
    let mut claimed_binding = None;
    let result = async {
        let pool = st.company_db.as_ref().ok_or_else(no_db)?;
        let (mut tx, binding, governance) = authorize_oauth_mutation(pool, company_id, &key, &headers, &admission).await?;
        let spec = registered_service(&mut tx, company_id, &key).await?.ok_or_else(|| failure(StatusCode::BAD_REQUEST, "connector_oauth_unsupported", "Direct sign-in is not supported for this connector."))?;
        if !valid_config_value(&body.session_id, 64) || !valid_config_value(&body.state, 128) || body.code.as_deref().is_some_and(|code| !valid_config_value(code, 8192)) || body.error.as_deref().is_some_and(|error| !valid_config_value(error, 256)) {
            return Err(failure(StatusCode::BAD_REQUEST, "connector_oauth_callback_invalid", "Invalid sign-in callback."));
        }
        let server_callback = providers::provider(spec.provider).is_some_and(|p| p.server_callback);
        let (grant, callback) = {
            let mut sessions = sessions.lock().map_err(|_| failure(StatusCode::SERVICE_UNAVAILABLE, "connector_oauth_unavailable", "Sign-in service is unavailable."))?;
            if let Some(saved) = sessions.saved(&body.session_id, &binding, &body.state, Instant::now()).map_err(session_error)? {
                return Ok(Json(saved));
            }
            let callback = if server_callback {
                if body.code.is_some() || body.error.is_some() {
                    return Err(failure(StatusCode::BAD_REQUEST, "connector_oauth_callback_invalid", "This provider must return approval to the registered Company OS callback."));
                }
                let pending = sessions.pending_mut(&body.session_id, &binding, &body.state, Instant::now()).map_err(session_error)?;
                let Some(callback) = pending.callback.clone() else { return Ok(Json(json!({"status":"waiting"}))); };
                callback
            } else {
                if body.code.is_some() == body.error.is_some() {
                    return Err(failure(StatusCode::BAD_REQUEST, "connector_oauth_callback_invalid", "Provide exactly one provider code or error."));
                }
                ProviderCallback { code: body.code.clone(), error: body.error.clone() }
            };
            (sessions.take(&body.session_id, &binding, Some(&body.state), Instant::now()).map_err(session_error)?, callback)
        };
        claimed_binding = Some(binding.clone());
        super::tool_catalog::record_governed_receipt_tx(&mut tx, company_id, &admission.actor, "connector_oauth_callback_claimed", "connector", &key, json!({"session_id": body.session_id, "provider": spec.provider, "provider_denied": callback.error.is_some()}), &governance).await?;
        tx.commit().await.map_err(|e| db_err("connector OAuth callback", e))?;
        if callback.error.is_some() {
            return Err(failure(StatusCode::BAD_REQUEST, "connector_oauth_provider_denied", "Sign-in was not approved at the provider. You can start again."));
        }
        let tokens = exchange_code(&grant, callback.code.as_deref().unwrap()).await.map_err(|message| failure(StatusCode::BAD_GATEWAY, "connector_oauth_exchange_failed", &message))?;
        if matches!(spec.provider, "google" | "microsoft") && tokens.get("refresh_token").and_then(Value::as_str).is_none() {
            return Err(failure(StatusCode::BAD_GATEWAY, "connector_oauth_offline_access_missing", "The provider did not grant offline access. Review the OAuth client registration and approve sign-in again."));
        }
        let scopes = granted_scopes(spec, &tokens).map_err(|message| failure(StatusCode::BAD_GATEWAY, "connector_oauth_scope_mismatch", message))?;
        let identity = provider_identity(spec, &tokens).await.map_err(|message| failure(StatusCode::BAD_GATEWAY, "connector_oauth_identity_failed", &message))?;
        let access_verified = verify_provider_access(spec, &tokens).await.map_err(|message| failure(StatusCode::FAILED_DEPENDENCY, "connector_oauth_access_failed", &message))?;
        if Instant::now() >= grant.deadline {
            return Err(failure(StatusCode::GONE, "connector_oauth_session_expired", "Sign-in expired before the account could be saved. Start again."));
        }
        // The connector is part of account_ref as well as connector_key: a
        // Sheets grant cannot replace a Gmail account's token or refresh token.
        let account_ref = format!("oauth:{}:{}", spec.key, identity.subject);
        let expires = token_expiry(spec.provider, &tokens).map_err(|message| failure(StatusCode::BAD_GATEWAY, "connector_oauth_token_invalid", message))?;
        let account_body = serde_json::from_value(json!({
            "provider": spec.account_provider, "account_ref": account_ref,
            "connector_key": spec.key, "user_ref": admission.actor,
            "account_label": identity.label, "scopes": scopes,
            "status": if super::account_connectors::tools(spec).is_empty() { "configured" } else { "active" },
            "auth_state": {"access_token": tokens["access_token"], "oauth_client": OAuthClient { granted_scopes: Some(scopes.clone()), ..grant.client }},
            "refresh_token": tokens.get("refresh_token").and_then(Value::as_str),
            "token_expires_at": expires, "token_refresh_status": "ok",
            "config_meta": {"oauth_provider": spec.provider, "connection_source": "native_oauth",
                "allowed_origins": [super::openapi_connector::canonical_origin(spec.base_url)],
                "native_tool_count": super::account_connectors::tools(spec).len()},
        })).map_err(|_| failure(StatusCode::INTERNAL_SERVER_ERROR, "connector_oauth_account_invalid", "The OAuth account could not be prepared."))?;
        // Use the original authenticated headers. This repeats the live
        // connector authority/vault checks after all external network I/O.
        let (_, Json(saved)) = super::connectors::put_oauth_connector_account(st.clone(), company_id, headers.clone(), account_body, spec, access_verified).await?;
        let response = json!({"status": "saved", "access_verified": access_verified, "account_label": identity.label, "account": saved["account"]});
        if let Ok(mut sessions) = sessions.lock() {
            sessions.settle(&body.session_id, &binding, response.clone());
        }
        Ok(Json(response))
    }.await;
    if result.is_err() {
        if let (Some(binding), Ok(mut sessions)) = (claimed_binding.as_ref(), sessions.lock()) {
            sessions.discard_failed(&body.session_id, binding);
        }
    }
    record_refusal(&st, &admission, &key, "complete", &result).await;
    result
}

async fn cancel_oauth(
    State(st): State<ConsoleState>,
    Path((company_id, key)): Path<(Uuid, String)>,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Extension(sessions): Extension<PendingSessions>,
    headers: HeaderMap,
    Json(body): Json<CancelBody>,
) -> ApiResult {
    let result = async {
        let pool = st.company_db.as_ref().ok_or_else(no_db)?;
        let (mut tx, binding, governance) =
            authorize_oauth_mutation(pool, company_id, &key, &headers, &admission).await?;
        sessions
            .lock()
            .map_err(|_| {
                failure(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "connector_oauth_unavailable",
                    "Sign-in service is unavailable.",
                )
            })?
            .take(&body.session_id, &binding, None, Instant::now())
            .map_err(session_error)?;
        super::tool_catalog::record_governed_receipt_tx(
            &mut tx,
            company_id,
            &admission.actor,
            "connector_oauth_cancelled",
            "connector",
            &key,
            json!({"session_id": body.session_id}),
            &governance,
        )
        .await?;
        tx.commit()
            .await
            .map_err(|e| db_err("connector OAuth cancellation", e))?;
        Ok(Json(json!({"status": "cancelled"})))
    }
    .await;
    record_refusal(&st, &admission, &key, "cancel", &result).await;
    result
}

async fn record_refusal(
    st: &ConsoleState,
    admission: &VerifiedMutationAdmission,
    key: &str,
    stage: &str,
    result: &ApiResult,
) {
    if let (Some(pool), Err((status, Json(error)))) = (st.company_db.as_ref(), result) {
        // Separate transaction after the failed operation has rolled back.
        // Neither provider response text nor codes/state/credentials enter it.
        let code = error
            .get("code")
            .and_then(Value::as_str)
            .unwrap_or("connector_oauth_refused");
        let mut tx = match pool.begin().await {
            Ok(tx) => tx,
            Err(error) => {
                tracing::warn!(
                    company_id = %admission.company_id, key, stage, error = %error,
                    "connector_oauth_refused governance event dropped: could not open transaction"
                );
                return;
            }
        };
        if let Err(error) = sqlx::query("SELECT company_set_tenant_context($1)")
            .bind(admission.company_id)
            .execute(&mut *tx)
            .await
        {
            tracing::warn!(
                company_id = %admission.company_id, key, stage, error = %error,
                "connector_oauth_refused governance event dropped: could not set tenant context"
            );
            return;
        }
        let recorded = sqlx::query("INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,origin) VALUES($1,$2,'connector_oauth_refused','connector',$3,$4,'system')")
            .bind(admission.company_id).bind(&admission.actor).bind(key.chars().take(128).collect::<String>())
            .bind(sqlx::types::Json(json!({"reason_code": code, "stage": stage, "http_status": status.as_u16()})))
            .execute(&mut *tx).await;
        match recorded {
            Ok(_) => {
                if let Err(error) = tx.commit().await {
                    tracing::warn!(
                        company_id = %admission.company_id, key, stage, error = %error,
                        "connector_oauth_refused governance event dropped: commit failed"
                    );
                }
            }
            Err(error) => {
                tracing::warn!(
                    company_id = %admission.company_id, key, stage, error = %error,
                    "connector_oauth_refused governance event insert failed"
                );
            }
        }
    }
}

fn validate_client(client: &OAuthClient, account_provider: &str) -> Result<Service, String> {
    let spec = service(&client.connector_key).ok_or("Unsupported stored OAuth connector")?;
    if spec.provider != client.provider
        || spec.account_provider != account_provider
        || !valid_config_value(&client.client_id, 1024)
        || client
            .client_secret
            .as_deref()
            .is_some_and(|value| !valid_config_value(value, 8192))
    {
        return Err("Stored OAuth client identity does not match this connector".into());
    }
    let descriptor =
        providers::provider(spec.provider).ok_or("Unsupported stored OAuth provider")?;
    if descriptor.secret_required && client.client_secret.is_none() {
        return Err("Stored OAuth client secret is missing".into());
    }
    let pinned = if spec.provider == "microsoft" {
        client
            .token_url
            .strip_prefix("https://login.microsoftonline.com/")
            .and_then(|tail| tail.strip_suffix("/oauth2/v2.0/token"))
            .is_some_and(microsoft_tenant)
    } else {
        client.token_url == descriptor.token
    };
    if !pinned {
        return Err("Stored OAuth token endpoint is not a pinned provider endpoint".into());
    }
    Ok(spec)
}

async fn exchange_code(grant: &PendingGrant, code: &str) -> Result<Value, String> {
    let spec = service(&grant.client.connector_key).ok_or("Unsupported OAuth connector")?;
    validate_client(&grant.client, spec.account_provider)?;
    let mut form = client_form(&grant.client);
    form.extend([
        ("grant_type".into(), "authorization_code".into()),
        ("code".into(), code.into()),
        ("redirect_uri".into(), grant.redirect_uri.clone()),
    ]);
    if providers::provider(spec.provider).is_some_and(|p| p.pkce) {
        form.push(("code_verifier".into(), grant.verifier.clone()));
    }
    token_request(&grant.client, &form).await
}

fn client_form(client: &OAuthClient) -> Vec<(String, String)> {
    let mut form = vec![("client_id".into(), client.client_id.clone())];
    if let Some(secret) = &client.client_secret {
        form.push(("client_secret".into(), secret.clone()));
    }
    form
}

/// None preserves the existing refresh path for older connector accounts.
/// A malformed direct-OAuth entry fails closed instead of silently falling back.
pub(super) async fn refresh_direct_token(
    account_provider: &str,
    refresh_token: &str,
    auth: &Value,
) -> Option<Result<Value, String>> {
    let raw = auth.get("oauth_client")?;
    Some(
        async {
            let client: OAuthClient = serde_json::from_value(raw.clone())
                .map_err(|_| "Stored OAuth client configuration is invalid")?;
            let spec = validate_client(&client, account_provider)?;
            let mut form = client_form(&client);
            form.extend([
                ("grant_type".into(), "refresh_token".into()),
                ("refresh_token".into(), refresh_token.into()),
            ]);
            if spec.provider == "microsoft" {
                form.push(("scope".into(), requested_scopes(spec).join(" ")));
            }
            let mut tokens = token_request(&client, &form).await?;
            if tokens.get("scope").is_none() {
                if let Some(scopes) = &client.granted_scopes {
                    tokens["scope"] = json!(scopes.join(" "));
                }
            }
            granted_scopes(spec, &tokens)?;
            token_expiry(spec.provider, &tokens)?;
            Ok(tokens)
        }
        .await,
    )
}

async fn token_request(oauth: &OAuthClient, form: &[(String, String)]) -> Result<Value, String> {
    tokio::time::timeout(Duration::from_secs(30), async {
        let client = super::openapi_connector::pinned_public_client(&oauth.token_url)
            .await
            .map_err(|_| "OAuth provider could not be reached")?;
        let request = client
            .post(&oauth.token_url)
            .header("Accept", "application/json");
        let request = if oauth.provider == "notion" {
            let body: serde_json::Map<String, Value> = form
                .iter()
                .filter(|(k, _)| !matches!(k.as_str(), "client_id" | "client_secret"))
                .map(|(k, v)| (k.clone(), Value::String(v.clone())))
                .collect();
            request
                .header("Notion-Version", "2022-06-28")
                .basic_auth(&oauth.client_id, oauth.client_secret.as_ref())
                .json(&body)
        } else {
            request.form(form)
        };
        let response = request
            .send()
            .await
            .map_err(|_| "OAuth provider request failed")?;
        let status = response.status();
        let body = super::openapi_connector::read_response_capped(response, MAX_PROVIDER_BYTES)
            .await
            .map_err(|_| "OAuth provider response could not be read")?;
        let mut tokens: Value = serde_json::from_str(&body)
            .map_err(|_| "OAuth provider returned an invalid response")?;
        if !status.is_success() {
            return Err(format!(
                "OAuth provider returned HTTP {}. Check the registration and try connecting again.",
                status.as_u16()
            ));
        }
        // Stripe now returns a connected account identity instead of an OAuth
        // access token. The platform credential stays encrypted in the vault;
        // every native tool call must also bind Stripe-Account to this identity.
        if oauth.provider == "stripe" && tokens.get("error").is_none() {
            tokens["stripe_user_id"]
                .as_str()
                .filter(|s| valid_stripe_account(s))
                .ok_or("Stripe did not confirm a connected account")?;
            tokens["access_token"] = json!(oauth
                .client_secret
                .as_deref()
                .ok_or("Stripe platform credential is missing")?);
            tokens["token_type"] = json!("bearer");
            tokens
                .as_object_mut()
                .ok_or("Invalid Stripe response")?
                .remove("refresh_token");
            tokens.as_object_mut().unwrap().remove("expires_in");
        }
        providers::validate_tokens(&oauth.provider, &tokens).map_err(str::to_string)?;
        Ok(tokens)
    })
    .await
    .map_err(|_| "OAuth provider request timed out".to_string())?
}

fn granted_scopes(spec: Service, tokens: &Value) -> Result<Vec<String>, &'static str> {
    providers::granted_scopes(spec.provider, spec.scopes, tokens)
}

pub(crate) fn valid_stripe_account(id: &str) -> bool {
    id.strip_prefix("acct_").is_some_and(|tail| {
        !tail.is_empty() && tail.len() <= 128 && tail.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}

fn token_expiry(
    provider: &str,
    tokens: &Value,
) -> Result<Option<chrono::DateTime<Utc>>, &'static str> {
    Ok(providers::expiry_seconds(provider, tokens)?
        .map(|seconds| Utc::now() + chrono::Duration::seconds(seconds)))
}

struct ProviderIdentity {
    subject: String,
    label: String,
}

async fn provider_identity(spec: Service, tokens: &Value) -> Result<ProviderIdentity, String> {
    // Stable account identity comes from the provider under this access token,
    // never by trusting an unverified JWT payload or browser-supplied email.
    let descriptor = providers::provider(spec.provider).ok_or("Unsupported provider")?;
    let endpoint = if spec.provider == "stripe" {
        let id = tokens["stripe_user_id"]
            .as_str()
            .filter(|id| valid_stripe_account(id))
            .ok_or("Stripe account identity is missing")?;
        format!("https://api.stripe.com/v1/accounts/{id}")
    } else {
        descriptor.identity.to_owned()
    };
    tokio::time::timeout(Duration::from_secs(20), async {
        let client = super::openapi_connector::pinned_public_client(&endpoint)
            .await
            .map_err(|_| "Provider account details could not be reached")?;
        let mut request = client.get(&endpoint).header("User-Agent", "Company-OS");
        if spec.provider == "notion" {
            request = request.header("Notion-Version", "2022-06-28");
        }
        if spec.provider == "slack" {
            request = client.post(&endpoint).form(&[] as &[(&str, &str)]);
        }
        let response = request
            .bearer_auth(
                tokens["access_token"]
                    .as_str()
                    .ok_or("Missing OAuth access token")?,
            )
            .send()
            .await
            .map_err(|_| "Provider account lookup failed")?;
        if !response.status().is_success() {
            return Err("Provider account lookup was not authorized".into());
        }
        let body = super::openapi_connector::read_response_capped(response, MAX_PROVIDER_BYTES)
            .await
            .map_err(|_| "Provider account response could not be read")?;
        let data: Value =
            serde_json::from_str(&body).map_err(|_| "Provider account response was invalid")?;
        let (subject, label) =
            providers::identity(spec.provider, &data, tokens).map_err(str::to_string)?;
        let label = super::account_connectors::account_label(spec, &data)
            .map(str::to_owned)
            .unwrap_or(label);
        Ok(ProviderIdentity { subject, label })
    })
    .await
    .map_err(|_| "Provider account lookup timed out".to_string())?
}

/// Check a minimal provider data surface without keeping business content.
/// APIs that require a caller-selected document ID are verified by the first
/// governed tool read; an identity response alone does not mark them checked.
async fn verify_provider_access(spec: Service, tokens: &Value) -> Result<bool, String> {
    let path = match spec.key {
        "microsoft_365_mail" => "/me/messages?$top=1&$select=id",
        "gmail_business" => "/users/me/profile",
        "google_drive" => "/files?pageSize=1&fields=files(id)",
        "google_calendar" => "/users/me/calendarList?maxResults=1",
        "google_analytics" => "/accountSummaries?pageSize=1",
        "youtube" => "/channels?part=id&mine=true&maxResults=1",
        "github" => "/user/repos?visibility=public&per_page=1",
        "slack" => "/conversations.list?types=public_channel&limit=1",
        "stripe" => "/balance",
        _ => return Ok(false),
    };
    let endpoint = format!("{}{path}", spec.base_url);
    tokio::time::timeout(Duration::from_secs(20), async {
        let client = super::openapi_connector::pinned_public_client(&endpoint).await
            .map_err(|_| "The provider service could not be reached".to_string())?;
        let mut request = client.get(&endpoint).header("User-Agent", "Company-OS").bearer_auth(tokens["access_token"].as_str().ok_or("Missing access token")?);
        if spec.provider == "stripe" {
            request = request.header("Stripe-Account", tokens["stripe_user_id"].as_str().filter(|id| valid_stripe_account(id)).ok_or("Stripe account identity missing")?);
        }
        let response = request.send().await.map_err(|_| "The provider access check failed".to_string())?;
        if !response.status().is_success() {
            return Err(format!("{} sign-in succeeded, but access to {} was refused (HTTP {}). Check that this account has access and the provider API is enabled.", spec.label, spec.display_name, response.status().as_u16()));
        }
        let body = super::openapi_connector::read_response_capped(response, MAX_PROVIDER_BYTES).await
            .map_err(|_| "The provider access check could not be read".to_string())?;
        let data: Value = serde_json::from_str(&body).map_err(|_| "The provider access check returned an invalid response".to_string())?;
        if spec.provider == "slack" && data["ok"] != true { return Err("Slack could not confirm access to the requested channels".into()); }
        Ok(true)
    }).await.map_err(|_| "The provider access check timed out".to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consent_is_pkce_bound_and_only_requests_the_selected_service() {
        let spec = service("gmail_business").unwrap();
        let setup = Setup {
            client: Some(OAuthClient {
                provider: "google".into(),
                connector_key: spec.key.into(),
                client_id: "registered-client".into(),
                client_secret: Some("server-secret".into()),
                token_url: GOOGLE_TOKEN.into(),
                granted_scopes: None,
            }),
            authorization_endpoint: "https://accounts.google.com/o/oauth2/v2/auth".into(),
            redirect_uri: None,
            missing: vec![],
            message: None,
        };
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let url = authorization_url(
            &setup,
            spec,
            "http://127.0.0.1:49152/connector/callback",
            "server-state",
            verifier,
        )
        .unwrap();
        let parsed = url::Url::parse(&url).unwrap();
        let query: std::collections::HashMap<_, _> = parsed.query_pairs().into_owned().collect();
        assert_eq!(parsed.host_str(), Some("accounts.google.com"));
        assert_eq!(
            query["code_challenge"],
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        assert_eq!(
            query["scope"],
            "https://www.googleapis.com/auth/gmail.readonly openid email"
        );
        assert_eq!(query["state"], "server-state");
        assert!(!url.contains("server-secret") && !url.contains(verifier));
    }

    #[test]
    fn stored_refresh_client_cannot_rebind_provider_or_endpoint() {
        let mut client = OAuthClient {
            provider: "google".into(),
            connector_key: "gmail_business".into(),
            client_id: "registered".into(),
            client_secret: Some("secret".into()),
            token_url: GOOGLE_TOKEN.into(),
            granted_scopes: None,
        };
        assert!(validate_client(&client, "gmail").is_ok());
        assert!(validate_client(&client, "google_drive").is_err());
        client.token_url = "https://oauth2.googleapis.com.evil.example/token".into();
        assert!(validate_client(&client, "gmail").is_err());
        client.token_url = "http://127.0.0.1:9999/token".into();
        assert!(validate_client(&client, "gmail").is_err());
    }

    #[test]
    fn microsoft_registered_public_client_omits_secret_and_pins_tenant_path() {
        let client = OAuthClient {
            provider: "microsoft".into(),
            connector_key: "microsoft_365_mail".into(),
            client_id: "registered-public-client".into(),
            client_secret: None,
            token_url: "https://login.microsoftonline.com/organizations/oauth2/v2.0/token".into(),
            granted_scopes: None,
        };
        assert!(validate_client(&client, "microsoft_graph").is_ok());
        assert_eq!(
            client_form(&client),
            vec![("client_id".into(), "registered-public-client".into())]
        );
        assert!(!microsoft_tenant("common/../../evil"));
    }

    #[test]
    fn unrelated_or_reduced_permissions_are_not_saved_as_requested_access() {
        let spec = service("gmail_business").unwrap();
        assert!(granted_scopes(
            spec,
            &json!({"scope": "openid email https://www.googleapis.com/auth/gmail.readonly"})
        )
        .is_ok());
        assert!(granted_scopes(spec, &json!({"scope": "openid email"})).is_err());
        assert!(granted_scopes(spec, &json!({"scope": "openid email https://www.googleapis.com/auth/gmail.readonly https://www.googleapis.com/auth/drive"})).is_err());
    }

    #[test]
    fn callback_and_start_do_not_accept_client_endpoints_or_credentials() {
        assert!(serde_json::from_value::<StartBody>(json!({"redirect_uri": "http://127.0.0.1:49152/connector/callback", "token_url": "https://evil.example/token"})).is_err());
        assert!(serde_json::from_value::<CompleteBody>(json!({"session_id":"id", "state":"state", "code":"code", "client_secret":"browser-secret"})).is_err());
    }
}
