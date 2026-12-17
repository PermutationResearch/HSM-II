//! Unit regressions for the optimizer response policy.
//!
//! These cover the half of `synthesize_patch` that decides what gets proposed,
//! which was previously reachable only through a live provider call and so went
//! unverified while `HSM_SI_LLM_PROPOSALS` defaults off.

use super::*;

fn attempt(rule: &str, status: &str) -> PriorAttempt {
    PriorAttempt {
        rule: rule.to_string(),
        patch_kind: "policy_guardrail".to_string(),
        status: status.to_string(),
        reject_kind: Some(REJECT_KIND_HARD_BLOCKED.to_string()),
        reject_reason: Some("hard-blocked: class='x' surface='y'".to_string()),
        effectiveness_score: None,
    }
}

/// A declined proposal and an unreachable provider must not collapse into the
/// same value: only the latter may fall through to the deterministic ladder.
#[test]
fn no_action_is_distinguishable_from_a_parse_failure() {
    let refuted = BTreeSet::new();
    let declined =
        parse_synthesized_patch(r#"{"action":"no_action"}"#, "tool_runtime", 2, &refuted);
    assert!(matches!(declined, Some(SynthesizedPatch::NoAction)));

    assert!(
        parse_synthesized_patch("provider exploded", "tool_runtime", 2, &refuted).is_none(),
        "unparseable output must stay None so the template ladder still runs"
    );
    assert!(
        parse_synthesized_patch(r#"{"patch_kind":"x"}"#, "tool_runtime", 2, &refuted).is_none(),
        "a response carrying no rule is a malformed response, not a decision"
    );
}

/// The prompt tells the optimizer not to repeat a spent rule. This asserts the
/// server does not depend on it obeying — at temperature 0 a disobedient model
/// would re-propose identically every cycle, which is the exact loop being closed.
#[test]
fn a_refuted_rule_returned_by_the_optimizer_is_discarded() {
    let rule = "Retry every failed tool exactly twice.";
    let refuted = BTreeSet::from([rule.to_string()]);
    let body =
        format!(r#"{{"target_surface":"skill_markdown","patch_kind":"retry","rule":"{rule}"}}"#);

    assert!(
        parse_synthesized_patch(&body, "tool_runtime", 1, &refuted).is_none(),
        "a re-proposed refuted rule must be dropped, not inserted"
    );

    // The identical response is accepted once that rule is no longer refuted,
    // proving the rejection is driven by the exclusion set and nothing else.
    assert!(matches!(
        parse_synthesized_patch(&body, "tool_runtime", 1, &BTreeSet::new()),
        Some(SynthesizedPatch::Proposal(..))
    ));
}

/// An unrecognised surface must land on the safe default rather than reaching
/// whatever applies the patch.
#[test]
fn an_unrecognised_target_surface_falls_back_to_the_allowlist_default() {
    let parsed = parse_synthesized_patch(
        r#"{"target_surface":"production_database","patch_kind":"k","rule":"Do the thing."}"#,
        "tool_runtime",
        0,
        &BTreeSet::new(),
    );
    let Some(SynthesizedPatch::Proposal(surface, _, patch)) = parsed else {
        panic!("expected a proposal");
    };
    assert_eq!(surface, "prompt_instruction");
    assert_eq!(patch["prior_attempts_considered"], 0);
}

/// A long refutation history must not crowd the actual failure evidence out of
/// the prompt, and what it drops has to be visible rather than silent.
#[test]
fn prior_attempt_rendering_is_bounded_and_declares_what_it_dropped() {
    assert_eq!(render_prior_attempts(&[]), "prior_attempts: none\n");

    let long = "x".repeat(400);
    let attempts: Vec<PriorAttempt> = (0..12)
        .map(|i| attempt(&format!("{long}-{i}"), "rejected"))
        .collect();
    let rendered = render_prior_attempts(&attempts);

    assert!(
        rendered.len() < PRIOR_ATTEMPT_PROMPT_BUDGET + 64,
        "rendered block ran to {} bytes, past the prompt budget",
        rendered.len()
    );
    assert!(
        rendered.contains("older attempt(s) omitted"),
        "truncation must be declared, not silent: {rendered}"
    );
}

/// An effectiveness rollback carries a measured score; a gate rejection carries
/// the gate's reason. Both have to survive into the prompt as distinct outcomes.
#[test]
fn outcome_lines_distinguish_a_measured_rollback_from_a_gate_rejection() {
    let mut rolled_back = attempt("Some rule.", "rolled_back");
    rolled_back.effectiveness_score = Some(0.25);
    assert!(rolled_back.outcome_line().contains("0.25"));
    assert!(rolled_back.outcome_line().contains("rolled back"));
    assert!(rolled_back.refutes_rule());

    let rejected = attempt("Some rule.", "rejected");
    assert!(rejected.outcome_line().contains("hard-blocked"));
    assert!(rejected.refutes_rule());

    let mut unevidenced = attempt("Some rule.", "rejected");
    unevidenced.reject_kind = Some(REJECT_KIND_NOT_YET_EVIDENCED.to_string());
    assert!(
        !unevidenced.refutes_rule(),
        "insufficient recurrence is not evidence against the rule"
    );

    let mut legacy = attempt("Some rule.", "rejected");
    legacy.reject_kind = None;
    assert!(
        !legacy.refutes_rule(),
        "a row predating reject_kind must degrade to the old behaviour, not suppress a rule"
    );
}
