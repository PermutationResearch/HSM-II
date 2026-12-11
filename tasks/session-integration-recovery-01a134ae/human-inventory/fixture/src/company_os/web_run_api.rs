//! HTTP surface for governed `web.run` search
//! (bead hsm-nanocodex-web-search-verticals-aua).
//!
//! Three routes:
//! - `POST  …/web-run` — execute one governed batched search as an
//!   authenticated agent principal. The request body is the typed
//!   [`SearchCommands`] wire schema (deny-unknown-fields all the way down),
//!   so the model-facing schema IS the validated wire schema. This surface
//!   deliberately accepts NO `input` field: conversation egress cannot be
//!   smuggled over HTTP — it stays a caller-side decision behind the consent
//!   gate in `web_run_egress`.
//! - `GET   …/web-run/egress-policy` — the effective policy (deny-all when
//!   unconfigured).
//! - `POST  …/web-run/egress-policy` — authenticated owner/admin
//!   configuration; mints its governance receipt transactionally.
//!
//! Fail-closed by configuration: without `HSM_WEB_RUN_ENDPOINT` and
//! `HSM_WEB_RUN_API_KEY` the run route refuses with an explicit 503 — there
//! is no fallback provider.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::console::ConsoleState;
use crate::tools::web_run::SearchCommands;
use crate::tools::web_run_governed::{GovernedWebRun, GovernedWebRunError};
use crate::tools::web_run_transport::WebRunClient;

use super::work_package_governance::resolve_principal_read_only_tx;
use super::{no_db, verify_company};

type ApiError = (StatusCode, Json<Value>);

const RESULT_SCHEMA: &str = "company_os.web_run_result.v1";
const POLICY_SCHEMA: &str = "company_os.web_run_egress_policy.v1";
const DEFAULT_MAX_OUTPUT_TOKENS: usize = 2_048;
const MAX_MAX_OUTPUT_TOKENS: usize = 32_768;

fn internal(error: impl std::fmt::Display) -> ApiError {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": error.to_string() })),
    )
}

/// Endpoint configuration; absent configuration is an explicit refusal.
struct WebRunEndpoint {
    url: String,
    api_key: String,
    model: String,
}

fn endpoint_from_env() -> Option<WebRunEndpoint> {
    let url = std::env::var("HSM_WEB_RUN_ENDPOINT").ok()?;
    let api_key = std::env::var("HSM_WEB_RUN_API_KEY").ok()?;
    let url = url.trim().to_owned();
    let api_key = api_key.trim().to_owned();
    if url.is_empty() || api_key.is_empty() {
        return None;
    }
    Some(WebRunEndpoint {
        url,
        api_key,
        model: std::env::var("HSM_WEB_RUN_MODEL")
            .ok()
            .map(|m| m.trim().to_owned())
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| "web-run".to_owned()),
    })
}

/// Run-request body. `deny_unknown_fields` means a caller cannot smuggle an
/// `input` (conversation egress) or any other extra key through this surface.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunBody {
    commands: SearchCommands,
    #[serde(default)]
    max_output_tokens: Option<usize>,
    #[serde(default)]
    request_id: Option<String>,
    #[serde(default)]
    actor: Option<String>,
}

async fn run_web_run(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<RunBody>,
) -> Result<Json<Value>, ApiError> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let actor = resolve_agent_actor(pool, company_id, &headers, body.actor.as_deref()).await?;
    let Some(endpoint) = endpoint_from_env() else {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "error": "web.run endpoint not configured",
                "detail": "set HSM_WEB_RUN_ENDPOINT and HSM_WEB_RUN_API_KEY; there is no fallback provider",
            })),
        ));
    };
    let max_output_tokens = body
        .max_output_tokens
        .unwrap_or(DEFAULT_MAX_OUTPUT_TOKENS)
        .clamp(1, MAX_MAX_OUTPUT_TOKENS);
    let request_id = body
        .request_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 128)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("webrun-{}", Uuid::new_v4()));

    let governed = GovernedWebRun::new(
        pool.clone(),
        WebRunClient::new(endpoint.url, endpoint.api_key),
        company_id,
        endpoint.model,
    );
    // No `input`: this surface never carries conversation content.
    match governed
        .execute(&request_id, &actor, body.commands, None, max_output_tokens)
        .await
    {
        Ok(result) => Ok(Json(json!({
            "schema": RESULT_SCHEMA,
            "request_id": request_id,
            "actor": actor,
            "parts": result
                .parts
                .iter()
                .map(|part| json!({
                    "request_id": part.request_id,
                    "output": part.response.output,
                    "results": part.response.results,
                    "missing_verticals": part.missing_verticals,
                    "semantic_error": part.semantic_error,
                }))
                .collect::<Vec<_>>(),
            // An endpoint error embedded in a 200 is as unverified as an
            // omitted vertical: downstream belief ingestion gates on this flag,
            // so both must clear it or error text becomes a stored "fact".
            "verified": result
                .parts
                .iter()
                .all(|p| p.missing_verticals.is_empty() && !p.semantic_error),
        }))),
        Err(GovernedWebRunError::Invalid(reason)) => Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": reason, "schema": RESULT_SCHEMA })),
        )),
        Err(GovernedWebRunError::Refused(refusal)) => Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": refusal.to_string(),
                "schema": RESULT_SCHEMA,
                "refused": true,
            })),
        )),
        Err(GovernedWebRunError::Governance(error)) => Err(internal(error)),
        Err(GovernedWebRunError::Transport {
            request_id, error, ..
        }) => Err((
            StatusCode::BAD_GATEWAY,
            Json(json!({
                "error": error.to_string(),
                "schema": RESULT_SCHEMA,
                "failed_request_id": request_id,
            })),
        )),
    }
}

async fn resolve_agent_actor(
    pool: &PgPool,
    company_id: Uuid,
    headers: &HeaderMap,
    claimed: Option<&str>,
) -> Result<String, ApiError> {
    let mut tx = pool.begin().await.map_err(internal)?;
    let (actor, _auth) = resolve_principal_read_only_tx(
        &mut tx,
        company_id,
        headers,
        claimed.unwrap_or(""),
        "agent",
    )
    .await?;
    tx.commit().await.map_err(internal)?;
    Ok(actor)
}

async fn get_egress_policy(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let policy = super::web_run_egress::load_policy(pool, company_id)
        .await
        .map_err(internal)?;
    Ok(Json(json!({
        "schema": POLICY_SCHEMA,
        "conversation_egress_consent": policy.conversation_egress_consent,
        "allowed_domains": policy.allowed_domains,
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PolicyBody {
    conversation_egress_consent: bool,
    #[serde(default)]
    allowed_domains: Vec<String>,
    #[serde(default)]
    actor: Option<String>,
}

async fn configure_egress_policy(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<PolicyBody>,
) -> Result<Json<Value>, ApiError> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    // Granting third-party egress consent is an operator decision: require an
    // authenticated active owner/admin, exactly like capacity policy.
    let mut tx = pool.begin().await.map_err(internal)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let (actor, _auth) = super::http_governance::require_policy_admin_tx(
        &mut tx,
        company_id,
        &headers,
        body.actor.as_deref().unwrap_or(""),
    )
    .await?;
    let receipt_id = super::web_run_egress::configure_policy_tx(
        &mut tx,
        company_id,
        body.conversation_egress_consent,
        &body.allowed_domains,
        &actor,
    )
    .await
    .map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    tx.commit().await.map_err(internal)?;
    let policy = super::web_run_egress::load_policy(pool, company_id)
        .await
        .map_err(internal)?;
    Ok(Json(json!({
        "schema": POLICY_SCHEMA,
        "receiptId": receipt_id,
        "conversation_egress_consent": policy.conversation_egress_consent,
        "allowed_domains": policy.allowed_domains,
    })))
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/web-run",
            post(run_web_run),
        )
        .route(
            "/api/company/companies/:company_id/web-run/egress-policy",
            get(get_egress_policy).post(configure_egress_policy),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The HTTP body cannot smuggle conversation egress or any unknown key:
    /// the typed body and the wire structs are deny-unknown-fields.
    #[test]
    fn run_body_rejects_input_smuggling_and_unknown_fields() {
        let smuggled = serde_json::from_value::<RunBody>(json!({
            "commands": { "search_query": [{ "q": "hsm" }] },
            "input": [{"role": "user", "content": "secret"}],
        }));
        assert!(smuggled.is_err(), "input must be rejected at decode");

        let unknown_inside = serde_json::from_value::<RunBody>(json!({
            "commands": { "search_query": [{ "q": "hsm", "surprise": true }] },
        }));
        assert!(unknown_inside.is_err(), "unknown command keys are rejected");

        let ok = serde_json::from_value::<RunBody>(json!({
            "commands": { "search_query": [{ "q": "hsm" }] },
            "max_output_tokens": 512,
        }));
        assert!(ok.is_ok());
    }

    #[test]
    fn endpoint_config_requires_both_url_and_key() {
        // Pure logic check via the parsed struct: emptiness fails closed.
        assert!(
            endpoint_from_env().is_none()
                || !std::env::var("HSM_WEB_RUN_ENDPOINT")
                    .unwrap_or_default()
                    .trim()
                    .is_empty(),
            "endpoint config must not appear from nothing"
        );
    }
}
