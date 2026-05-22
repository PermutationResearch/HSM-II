//! Gate enforcement: a verifier must not be the same actor as the subject under review.
//!
//! Product docs describe this as the **separate-verifier** rule. These helpers are used at
//! HTTP handlers where an `actor` / `reviewer` / `decided_by` can approve or promote work.

use axum::http::StatusCode;
use axum::Json;
use serde_json::{json, Value};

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

/// Human / platform operators are allowed to break ties (email approve, promotion, etc.).
pub fn is_platform_operator(actor: &str) -> bool {
    matches!(
        normalize_actor(actor).as_str(),
        "admin"
            | "human"
            | "operator"
            | "operator-ui"
            | "system"
            | "automation_worker"
            | "ralph-reviewer"
    )
}

/// Reject when verifier and subject are the same agent persona.
pub fn require_distinct_verifier(
    verifier: &str,
    subject: &str,
    context: &str,
) -> Result<(), (StatusCode, Json<Value>)> {
    if subject.trim().is_empty() || verifier.trim().is_empty() {
        return Ok(());
    }
    if is_platform_operator(verifier) {
        return Ok(());
    }
    if actors_same(verifier, subject) {
        return Err(separate_verifier_error(context, verifier, subject));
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
    fn platform_operator_bypasses() {
        assert!(is_platform_operator("operator-ui"));
        assert!(!is_platform_operator("sales-sdr"));
    }

    #[test]
    fn require_distinct_blocks_self_review() {
        let err = require_distinct_verifier("worker-a", "worker-a", "test").unwrap_err();
        assert_eq!(err.0, StatusCode::FORBIDDEN);
    }

    #[test]
    fn require_distinct_allows_operator() {
        assert!(require_distinct_verifier("operator-ui", "worker-a", "test").is_ok());
    }
}
