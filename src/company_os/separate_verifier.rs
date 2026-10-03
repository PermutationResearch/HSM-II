//! Gate enforcement: a verifier must not be the same actor as the subject under review.
//!
//! Product docs describe this as the **separate-verifier** rule. These helpers are used at
//! HTTP handlers where an `actor` / `reviewer` / `decided_by` can approve or promote work.

use axum::Json;
use axum::http::StatusCode;
use serde_json::{Value, json};

use super::work_package_governance::AuthenticatedCompanyAgent;

/// Normalize persona / agent identifiers for equality checks.
pub fn normalize_actor(id: &str) -> String {
    id.trim().to_ascii_lowercase()
}

/// True when both sides refer to the same non-empty actor (case-insensitive).
pub fn actors_same(verifier: &str, subject: &str) -> bool {
    let v = normalize_actor(verifier);
    let s = normalize_actor(subject);
    !v.is_empty() && v == s
}

/// Reject when an untrusted verifier claim and subject are the same persona.
pub fn require_distinct_verifier(
    verifier: &str,
    subject: &str,
    context: &str,
) -> Result<(), (StatusCode, Json<Value>)> {
    if subject.trim().is_empty() || verifier.trim().is_empty() {
        return Ok(());
    }
    if actors_same(verifier, subject) {
        return Err(separate_verifier_error(context, verifier, subject));
    }
    Ok(())
}

/// Ensure a compatibility identity field agrees with the immutable principal
/// resolved from `x-hsm-principal-token`.
pub(crate) fn require_claim_matches_authenticated_verifier<'a>(
    verifier: &'a AuthenticatedCompanyAgent,
    claimed: Option<&str>,
    context: &str,
) -> Result<&'a str, (StatusCode, Json<Value>)> {
    if let Some(claimed) = claimed.map(str::trim).filter(|value| !value.is_empty()) {
        if !actors_same(&verifier.actor, claimed) {
            return Err((
                StatusCode::FORBIDDEN,
                Json(json!({
                    "error": "verifier_does_not_match_authenticated_principal",
                    "message": "Verifier identity is derived from the authenticated principal token",
                    "context": context,
                    "claimed_verifier": claimed,
                    "authenticated_verifier": verifier.actor,
                })),
            ));
        }
    }
    Ok(&verifier.actor)
}

/// Ensure a submitted proposer name agrees with the principal that authored
/// the proposal. Without this binding, a caller could name somebody else and
/// then pass the separate-verifier check with its own token.
pub(crate) fn require_claim_matches_authenticated_proposer<'a>(
    proposer: &'a AuthenticatedCompanyAgent,
    claimed: Option<&str>,
    context: &str,
) -> Result<&'a str, (StatusCode, Json<Value>)> {
    if let Some(claimed) = claimed.map(str::trim).filter(|value| !value.is_empty()) {
        if !actors_same(&proposer.actor, claimed) {
            return Err((
                StatusCode::FORBIDDEN,
                Json(json!({
                    "error": "proposer_does_not_match_authenticated_principal",
                    "message": "Proposer identity is derived from the authenticated principal token",
                    "context": context,
                    "claimed_proposer": claimed,
                    "authenticated_proposer": proposer.actor,
                })),
            ));
        }
    }
    Ok(&proposer.actor)
}

/// Apply separate-verifier policy to a principal-token-authenticated actor.
/// Authentication makes the name attributable; it never grants a self-review
/// exception based on a privileged-looking display name.
pub(crate) fn require_distinct_authenticated_verifier(
    verifier: &AuthenticatedCompanyAgent,
    subject: &str,
    context: &str,
) -> Result<(), (StatusCode, Json<Value>)> {
    require_distinct_verifier(&verifier.actor, subject, context)
}

/// Immutable-identity form of the separate-verifier rule. Use this whenever
/// the proposal ledger retains the originating company-agent UUID.
pub(crate) fn require_distinct_authenticated_principal(
    verifier: &AuthenticatedCompanyAgent,
    subject_principal_id: uuid::Uuid,
    subject_display_name: &str,
    context: &str,
) -> Result<(), (StatusCode, Json<Value>)> {
    if verifier.principal_id == subject_principal_id {
        return Err(separate_verifier_error(
            context,
            &verifier.actor,
            subject_display_name,
        ));
    }
    Ok(())
}

pub fn separate_verifier_error(
    context: &str,
    verifier: &str,
    subject: &str,
) -> (StatusCode, Json<Value>) {
    (
        StatusCode::FORBIDDEN,
        Json(json!({
            "error": "separate_verifier_required",
            "message": "Verifier must be a different actor than the subject under review",
            "context": context,
            "verifier": verifier.trim(),
            "subject": subject.trim(),
        })),
    )
}

/// Extract proposer / fixer identity from improvement-run JSON metadata.
pub fn proposer_from_meta(meta: &Value) -> Option<String> {
    for key in ["proposed_by", "fixer", "author", "run_by", "actor", "agent"] {
        if let Some(s) = meta.get(key).and_then(|v| v.as_str()) {
            let t = s.trim();
            if !t.is_empty() {
                return Some(t.to_string());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_actor_detected_case_insensitive() {
        assert!(actors_same("Dex", "dex"));
        assert!(!actors_same("Dex", "Quinn"));
    }

    #[test]
    fn require_distinct_blocks_self_review() {
        let err = require_distinct_verifier("worker-a", "worker-a", "test").unwrap_err();
        assert_eq!(err.0, StatusCode::FORBIDDEN);
    }

    #[test]
    fn raw_platform_operator_string_cannot_bypass_distinctness() {
        assert!(require_distinct_verifier("operator", "operator", "test").is_err());
    }

    fn authenticated(actor: &str) -> AuthenticatedCompanyAgent {
        AuthenticatedCompanyAgent {
            actor: actor.to_string(),
            principal_token_id: uuid::Uuid::nil(),
            principal_id: uuid::Uuid::nil(),
            principal_token: "test-token".to_string(),
        }
    }

    #[test]
    fn authenticated_operator_names_do_not_get_a_self_review_exception() {
        let operator = authenticated("operator");
        assert!(require_distinct_authenticated_verifier(&operator, "operator", "test").is_err());
        assert!(
            require_claim_matches_authenticated_verifier(
                &operator,
                Some("forged-reviewer"),
                "test"
            )
            .is_err()
        );
    }

    #[test]
    fn principal_id_prevents_rename_based_self_review() {
        let mut renamed = authenticated("alice");
        renamed.principal_id = uuid::Uuid::from_u128(7);
        renamed.actor = "bob".to_string();
        assert!(
            require_distinct_authenticated_principal(
                &renamed,
                uuid::Uuid::from_u128(7),
                "alice",
                "test"
            )
            .is_err()
        );
    }
}
