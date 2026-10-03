//! Fail-closed provenance checks for consequential worker answers.

use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GroundingFailure {
    pub reason: &'static str,
    pub invalid_refs: Vec<String>,
}

fn evidence_refs(answer: &str) -> Vec<String> {
    let mut refs = Vec::new();
    let mut rest = answer;
    while let Some(start) = rest.find("[evidence:") {
        let after = &rest[start + "[evidence:".len()..];
        let Some(end) = after.find(']') else {
            break;
        };
        let reference = after[..end].trim();
        if !reference.is_empty() {
            refs.push(reference.to_string());
        }
        rest = &after[end + 1..];
    }
    refs
}

pub(crate) fn verify_high_risk_answer(
    answer: &str,
    run_id: Uuid,
    recorded_tool_calls: usize,
    context_digest: &str,
) -> Result<Vec<String>, GroundingFailure> {
    let refs = evidence_refs(answer);
    if refs.is_empty() {
        return Err(GroundingFailure {
            reason: "missing_evidence_reference",
            invalid_refs: Vec::new(),
        });
    }
    let run_trace = format!("tool_trace:{run_id}");
    let context = format!("context:{context_digest}");
    let invalid_refs = refs
        .iter()
        .filter(|reference| match reference.as_str() {
            value if value == context => false,
            value if value == run_trace && recorded_tool_calls > 0 => false,
            _ => true,
        })
        .cloned()
        .collect::<Vec<_>>();
    if !invalid_refs.is_empty() {
        return Err(GroundingFailure {
            reason: "invalid_or_unrecorded_evidence_reference",
            invalid_refs,
        });
    }
    Ok(refs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn high_risk_answers_require_typed_recorded_evidence() {
        let run_id = Uuid::new_v4();
        assert_eq!(
            verify_high_risk_answer("Ship it", run_id, 1, "sha256:abc")
                .unwrap_err()
                .reason,
            "missing_evidence_reference"
        );
        assert!(
            verify_high_risk_answer(
                &format!("Verified. [evidence:tool_trace:{run_id}]"),
                run_id,
                1,
                "sha256:abc"
            )
            .is_ok()
        );
        assert!(
            verify_high_risk_answer(
                &format!("Unverified. [evidence:tool_trace:{run_id}]"),
                run_id,
                0,
                "sha256:abc"
            )
            .is_err()
        );
        assert!(
            verify_high_risk_answer(
                "Policy says so. [evidence:context:sha256:abc]",
                run_id,
                0,
                "sha256:abc"
            )
            .is_ok()
        );
        assert!(
            verify_high_risk_answer("Claim. [evidence:file:/tmp/guess]", run_id, 1, "sha256:abc")
                .is_err()
        );
    }
}
