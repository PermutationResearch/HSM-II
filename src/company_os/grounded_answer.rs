//! Fail-closed provenance checks for consequential worker answers.

use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GroundingFailure {
    pub reason: &'static str,
    pub invalid_refs: Vec<String>,
}

/// Extractive evidence only. An exact quote establishes what the record
/// says, not whether it is true or whether an inferred action is warranted.
pub(crate) fn verify_high_risk_answer(
    answer: &str,
    run_id: Uuid,
    durable_tool_messages: &[String],
    context_digest: &str,
    context_text: &str,
) -> Result<Vec<String>, GroundingFailure> {
    let missing = || GroundingFailure {
        reason: "missing_evidence_reference",
        invalid_refs: Vec::new(),
    };
    let run_trace = format!("tool_trace:{run_id}");
    let context = format!("context:{context_digest}");
    let mut refs = Vec::new();
    for line in answer
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        let (claim, reference) = line
            .strip_suffix(']')
            .and_then(|text| text.rsplit_once(" [evidence:"))
            .ok_or_else(missing)?;
        let claim = claim.trim();
        if claim.is_empty() || claim.contains("[evidence:") {
            return Err(missing());
        }
        let matches = |source: &str| source.lines().any(|record| record.trim() == claim);
        let supported = if reference == context {
            matches(context_text)
        } else if reference == run_trace && !durable_tool_messages.is_empty() {
            durable_tool_messages.iter().any(|message| matches(message))
        } else {
            return Err(GroundingFailure {
                reason: "invalid_or_unrecorded_evidence_reference",
                invalid_refs: vec![reference.chars().take(128).collect()],
            });
        };
        if !supported {
            return Err(GroundingFailure {
                reason: "claim_not_in_cited_record",
                invalid_refs: vec![reference.to_owned()],
            });
        }
        refs.push(reference.to_owned());
    }
    if refs.is_empty() {
        return Err(missing());
    }
    Ok(refs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_claim_must_match_the_cited_record() {
        let run = Uuid::new_v4();
        let verify = |answer: &str| {
            verify_high_risk_answer(
                answer,
                run,
                &[],
                "sha256:abc",
                "Payment rejected\nInvoice was not approved",
            )
        };
        assert!(verify("Payment rejected [evidence:context:sha256:abc]").is_ok());
        assert!(verify("Payment approved [evidence:context:sha256:abc]").is_err());
        assert!(
            verify("Payment approved\nPayment rejected [evidence:context:sha256:abc]").is_err()
        );
        assert!(verify("approved [evidence:context:sha256:abc]").is_err());
        assert!(verify("Payment rejected [evidence:context:sha256:abc] Proceed.").is_err());
    }

    #[test]
    fn high_risk_answers_require_typed_recorded_evidence() {
        let run_id = Uuid::new_v4();
        assert!(verify_high_risk_answer(
            &format!("Approved [evidence:tool_trace:{run_id}]"),
            run_id,
            &["Denied".into()],
            "sha256:abc",
            "Approved"
        )
        .is_err());
        assert_eq!(
            verify_high_risk_answer("Ship it", run_id, &[], "sha256:abc", "")
                .unwrap_err()
                .reason,
            "missing_evidence_reference"
        );
        assert!(verify_high_risk_answer(
            &format!("Verified. [evidence:tool_trace:{run_id}]"),
            run_id,
            &["Verified.".into()],
            "sha256:abc",
            ""
        )
        .is_ok());
        assert!(verify_high_risk_answer(
            &format!("Unverified. [evidence:tool_trace:{run_id}]"),
            run_id,
            &[],
            "sha256:abc",
            "Unverified."
        )
        .is_err());
        assert!(verify_high_risk_answer(
            "Policy says so. [evidence:context:sha256:abc]",
            run_id,
            &[],
            "sha256:abc",
            "Policy says so."
        )
        .is_ok());
        assert!(verify_high_risk_answer(
            "Claim. [evidence:file:/tmp/guess]",
            run_id,
            &[],
            "sha256:abc",
            "Claim."
        )
        .is_err());
    }
}
