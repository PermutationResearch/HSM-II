//! Credential Verifier — checks whether a stored credential is still valid before
//! initiating a re-authentication flow.
//!
//! Each provider is modelled as a lightweight HTTP probe against a known endpoint.
//! The [`CredVerifier`] is intentionally stateless; callers decide what to do
//! with the returned [`VerifyOutcome`].
//!
//! ## Supported adapters
//!
//! | Adapter                  | Probe                                              |
//! |--------------------------|---------------------------------------------------|
//! | `Supabase`               | `GET {project_url}/rest/v1/` with `apikey` header |
//! | `OpenAi`                 | `GET https://api.openai.com/v1/models`            |
//! | `Anthropic`              | `GET https://api.anthropic.com/v1/models`         |
//! | `Generic { probe_url, expected_status }` | arbitrary GET probe          |
//!
//! ## Re-auth recommendation
//!
//! ```
//! use hyper_stigmergy::personal::harness_verification_gate::{suggest_reauth, VerifyOutcome};
//! let outcome = VerifyOutcome::Unauthorized;
//! assert!(suggest_reauth(&outcome));
//! ```

use std::time::Duration;

use reqwest::{header, Client};

// ─── Outcome ─────────────────────────────────────────────────────────────────

/// Result of probing a credential against its provider endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerifyOutcome {
    /// Credential accepted — still valid.
    Ok,
    /// 401 or 403 — the credential has been revoked or expired; re-auth is needed.
    Unauthorized,
    /// 429 — rate-limited; back off before retrying, but don't re-auth yet.
    RateLimit,
    /// Network failure (DNS, TLS, timeout, …).
    NetworkError(String),
    /// Unexpected HTTP status from provider.
    Unknown { status: u16 },
}

/// Returns `true` when the outcome signals that re-authentication is recommended.
///
/// Network errors and rate-limits are not re-auth triggers; only confirmed
/// auth failures are.
pub fn suggest_reauth(outcome: &VerifyOutcome) -> bool {
    matches!(outcome, VerifyOutcome::Unauthorized)
}

// ─── Provider adapters ────────────────────────────────────────────────────────

/// Describes where and how to probe a credential.
#[derive(Debug, Clone)]
pub enum ProviderAdapter {
    /// Supabase anon/service-role key.  `project_url` is e.g. `https://xyzxyz.supabase.co`.
    Supabase { project_url: String },
    /// OpenAI API key — `Authorization: Bearer {token}`.
    OpenAi,
    /// Anthropic API key — `x-api-key: {token}`.
    Anthropic,
    /// Any provider: send GET to `probe_url` and expect `expected_status`.
    Generic { probe_url: String, expected_status: u16 },
}

impl ProviderAdapter {
    /// Return a human-readable name for logging.
    pub fn name(&self) -> &str {
        match self {
            ProviderAdapter::Supabase { .. } => "supabase",
            ProviderAdapter::OpenAi => "openai",
            ProviderAdapter::Anthropic => "anthropic",
            ProviderAdapter::Generic { .. } => "generic",
        }
    }
}

// ─── CredVerifier ────────────────────────────────────────────────────────────

/// Stateless credential verifier.  Can be shared across threads as `Arc<CredVerifier>`.
pub struct CredVerifier {
    client: Client,
}

impl CredVerifier {
    /// Create with a 10-second request timeout.
    pub fn new() -> Self {
        Self::with_timeout(Duration::from_secs(10))
    }

    pub fn with_timeout(timeout: Duration) -> Self {
        let client = Client::builder()
            .timeout(timeout)
            .user_agent("hsm-ii/1.0 (cred-verifier)")
            .build()
            .unwrap_or_default();
        Self { client }
    }

    /// Probe `provider` with `token` and return an outcome.
    pub async fn verify(&self, provider: &ProviderAdapter, token: &str) -> VerifyOutcome {
        let result = match provider {
            ProviderAdapter::Supabase { project_url } => {
                self.probe_supabase(project_url, token).await
            }
            ProviderAdapter::OpenAi => self.probe_openai(token).await,
            ProviderAdapter::Anthropic => self.probe_anthropic(token).await,
            ProviderAdapter::Generic { probe_url, expected_status } => {
                self.probe_generic(probe_url, token, *expected_status).await
            }
        };

        let outcome = result.unwrap_or_else(|e| VerifyOutcome::NetworkError(e.to_string()));
        tracing::debug!(
            target: "hsm.harness_verification_gate",
            provider = provider.name(),
            ?outcome,
            "credential verification"
        );
        outcome
    }

    // ── Supabase ─────────────────────────────────────────────────────────────

    /// Probe `{project_url}/rest/v1/` with the Supabase `apikey` header.
    ///
    /// Supabase returns 200 for a valid anon/service-role key, 401 for an invalid one.
    async fn probe_supabase(
        &self,
        project_url: &str,
        token: &str,
    ) -> Result<VerifyOutcome, reqwest::Error> {
        let url = format!("{}/rest/v1/", project_url.trim_end_matches('/'));
        let resp = self
            .client
            .get(&url)
            .header("apikey", token)
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .send()
            .await?;
        Ok(status_to_outcome(resp.status().as_u16()))
    }

    // ── OpenAI ───────────────────────────────────────────────────────────────

    async fn probe_openai(&self, token: &str) -> Result<VerifyOutcome, reqwest::Error> {
        let resp = self
            .client
            .get("https://api.openai.com/v1/models")
            .bearer_auth(token)
            .send()
            .await?;
        Ok(status_to_outcome(resp.status().as_u16()))
    }

    // ── Anthropic ────────────────────────────────────────────────────────────

    async fn probe_anthropic(&self, token: &str) -> Result<VerifyOutcome, reqwest::Error> {
        let resp = self
            .client
            .get("https://api.anthropic.com/v1/models")
            .header("x-api-key", token)
            .header("anthropic-version", "2023-06-01")
            .send()
            .await?;
        Ok(status_to_outcome(resp.status().as_u16()))
    }

    // ── Generic ──────────────────────────────────────────────────────────────

    async fn probe_generic(
        &self,
        probe_url: &str,
        token: &str,
        expected_status: u16,
    ) -> Result<VerifyOutcome, reqwest::Error> {
        let resp = self
            .client
            .get(probe_url)
            .bearer_auth(token)
            .send()
            .await?;
        let status = resp.status().as_u16();
        if status == expected_status {
            Ok(VerifyOutcome::Ok)
        } else {
            Ok(status_to_outcome(status))
        }
    }
}

impl Default for CredVerifier {
    fn default() -> Self {
        Self::new()
    }
}

// ─── Helpers ─────────────────────────────────────────────────────────────────

fn status_to_outcome(status: u16) -> VerifyOutcome {
    match status {
        200..=299 => VerifyOutcome::Ok,
        401 | 403 => VerifyOutcome::Unauthorized,
        429 => VerifyOutcome::RateLimit,
        other => VerifyOutcome::Unknown { status: other },
    }
}

// ─── Re-auth advisor ─────────────────────────────────────────────────────────

/// Suggested action after a verification outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReauthAction {
    /// Nothing to do; credential is valid.
    None,
    /// Prompt the user / operator to re-authenticate.
    RotateCredential { reason: String },
    /// Back off `secs` seconds before trying again.
    BackOff { secs: u64 },
}

/// Full re-auth decision tree beyond the simple boolean [`suggest_reauth`].
pub fn reauth_action(outcome: &VerifyOutcome) -> ReauthAction {
    match outcome {
        VerifyOutcome::Ok => ReauthAction::None,
        VerifyOutcome::Unauthorized => ReauthAction::RotateCredential {
            reason: "provider returned 401/403 — token revoked or expired".into(),
        },
        VerifyOutcome::RateLimit => ReauthAction::BackOff { secs: 60 },
        VerifyOutcome::NetworkError(msg) => ReauthAction::BackOff {
            secs: 30,
        },
        VerifyOutcome::Unknown { status } => {
            if *status >= 500 {
                ReauthAction::BackOff { secs: 120 }
            } else {
                ReauthAction::RotateCredential {
                    reason: format!("unexpected provider status {status}"),
                }
            }
        }
    }
}

// ─── Tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggest_reauth_only_for_unauthorized() {
        assert!(suggest_reauth(&VerifyOutcome::Unauthorized));
        assert!(!suggest_reauth(&VerifyOutcome::Ok));
        assert!(!suggest_reauth(&VerifyOutcome::RateLimit));
        assert!(!suggest_reauth(&VerifyOutcome::NetworkError("timeout".into())));
        assert!(!suggest_reauth(&VerifyOutcome::Unknown { status: 500 }));
    }

    #[test]
    fn status_mapping() {
        assert_eq!(status_to_outcome(200), VerifyOutcome::Ok);
        assert_eq!(status_to_outcome(204), VerifyOutcome::Ok);
        assert_eq!(status_to_outcome(401), VerifyOutcome::Unauthorized);
        assert_eq!(status_to_outcome(403), VerifyOutcome::Unauthorized);
        assert_eq!(status_to_outcome(429), VerifyOutcome::RateLimit);
        assert_eq!(status_to_outcome(503), VerifyOutcome::Unknown { status: 503 });
    }

    #[test]
    fn reauth_action_decisions() {
        assert_eq!(reauth_action(&VerifyOutcome::Ok), ReauthAction::None);
        assert!(matches!(
            reauth_action(&VerifyOutcome::Unauthorized),
            ReauthAction::RotateCredential { .. }
        ));
        assert!(matches!(
            reauth_action(&VerifyOutcome::RateLimit),
            ReauthAction::BackOff { secs: 60 }
        ));
        assert!(matches!(
            reauth_action(&VerifyOutcome::Unknown { status: 503 }),
            ReauthAction::BackOff { secs: 120 }
        ));
        assert!(matches!(
            reauth_action(&VerifyOutcome::Unknown { status: 400 }),
            ReauthAction::RotateCredential { .. }
        ));
    }

    #[test]
    fn provider_names() {
        assert_eq!(ProviderAdapter::OpenAi.name(), "openai");
        assert_eq!(ProviderAdapter::Anthropic.name(), "anthropic");
        assert_eq!(
            ProviderAdapter::Supabase { project_url: "https://x.supabase.co".into() }.name(),
            "supabase"
        );
    }
}
