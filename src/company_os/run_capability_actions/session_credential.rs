//! A governed run asks for its own model-provider session credential.
//!
//! The desktop and other host-launched adapters authenticate with the run's
//! signed capability grant, the same transport the native-action routes use.
//! The answer is a session gateway token bound to this run, never the company
//! key, and it cannot outlive the grant.

use super::*;
use crate::company_os::session_gateway::{self, Upstream};
use crate::company_os::vendor_cli_lane::VendorProvider;

#[derive(Debug, Deserialize)]
pub(super) struct SessionCredentialBody {
    grant_payload: String,
    grant_signature: String,
}

/// The one upstream a grant's provider and model may use, if any.
pub(super) fn upstream_for(provider: &str, model: &str) -> Option<Upstream> {
    if model.starts_with("openrouter/") {
        return Some(Upstream::OpenRouter);
    }
    match provider {
        "claude-code" | "claude" => Some(Upstream::Anthropic),
        _ => None,
    }
}

/// The company vault entries that hold this upstream's key.
fn vault_provider(upstream: Upstream) -> Option<VendorProvider> {
    match upstream {
        Upstream::Anthropic => Some(VendorProvider::ClaudeCode),
        Upstream::OpenRouter => Some(VendorProvider::OpenCode),
        Upstream::OpenAi => None,
    }
}

pub(super) async fn session_credential(
    State(state): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    Json(body): Json<SessionCredentialBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = state.company_db.as_ref().ok_or_else(super::super::no_db)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error_value| {
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "run_capability_transaction_failed",
                error_value.to_string(),
            )
        })?;
    // Serialize against authority changes (an agent revoked mid-request), as
    // the other grant-authenticated capability routes do.
    super::super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    // Signature, expiry, tenant, run identity and a running run.
    let claims = validate_live_grant_tx(
        &mut tx,
        company_id,
        run_id,
        &body.grant_payload,
        &body.grant_signature,
        true,
    )
    .await?;
    tx.commit().await.map_err(|error_value| {
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "run_capability_transaction_failed",
            error_value.to_string(),
        )
    })?;
    let upstream = upstream_for(&claims.provider, &claims.model)
        .filter(|upstream| vault_provider(*upstream).is_some())
        .ok_or_else(|| {
            error(
                StatusCode::CONFLICT,
                "session_credential_upstream_unsupported",
                "this run's provider has no session gateway route",
            )
        })?;
    let vault = vault_provider(upstream).expect("filtered above");
    let key =
        crate::company_os::vendor_cli_lane::resolve_provider_credential(pool, company_id, vault)
            .await
            .map_err(|_| {
                error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "session_credential_vault_failed",
                    "the company provider credential could not be read",
                )
            })?
            .ok_or_else(|| {
                error(
                    StatusCode::CONFLICT,
                    "session_credential_not_configured",
                    "the company has no connected credential for this provider",
                )
            })?;
    let remaining = claims.expires_at_unix.saturating_sub(now_unix()?);
    if remaining <= 0 {
        return Err(error(
            StatusCode::UNAUTHORIZED,
            "run_capability_invalid",
            "run grant has expired",
        ));
    }
    let credential = session_gateway::issuer().issue(
        company_id,
        run_id,
        upstream,
        key,
        std::time::Duration::from_secs(remaining as u64),
        session_gateway::configured_token_budget(),
        &session_gateway::api_base_for_sessions(),
    );
    tracing::info!(
        target: "hsm_worker_receipts",
        %company_id, %run_id,
        credential_id = %credential.credential_id,
        upstream = upstream.slug(),
        expires_in = credential.expires_in.as_secs(),
        "session credential issued to a governed run"
    );
    Ok(Json(json!({
        "credential_id": credential.credential_id,
        "upstream": upstream.slug(),
        "token": credential.token,
        "base_url": credential.base_url,
        "expires_in": credential.expires_in.as_secs(),
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_grant_maps_to_at_most_one_upstream() {
        assert_eq!(
            upstream_for("omp", "openrouter/stealth/ox-alpha"),
            Some(Upstream::OpenRouter)
        );
        assert_eq!(
            upstream_for("claude-code", "claude-opus-5"),
            Some(Upstream::Anthropic)
        );
        assert_eq!(upstream_for("codex", "gpt-5"), None);
        assert_eq!(upstream_for("omp", "local/llama"), None);
    }
}
