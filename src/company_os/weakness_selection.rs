//! Finite-language weakest-valid-hypothesis selection.
//!
//! This implements the selection rule from Bennett, "The Optimal Choice of
//! Hypothesis Is the Weakest, Not the Shortest" (arXiv:2301.12987v4) for an
//! explicitly enumerated implementable language. It deliberately does not use
//! prompt bytes, token count, or assertion count as a proxy for weakness.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use serde_json::{Value, json};

const PAPER_ID: &str = "arXiv:2301.12987v4";
pub(crate) const TEMPLATE_LANGUAGE_VERSION: &str = "hsm.si.guardrail-language.v1";
/// The degenerate rung of every class ladder. Never a model of the observed
/// task, so the selector never picks it; named here so the rule text has one
/// definition shared by the ladder filter and the candidate receipt.
const UNCONSTRAINED_RULE: &str = "Avoid the failure.";

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Statement {
    pub id: String,
    pub atoms: BTreeSet<String>,
}

impl Statement {
    pub(crate) fn new(id: impl Into<String>, atoms: &[&str]) -> Self {
        Self {
            id: id.into(),
            atoms: atoms.iter().map(|atom| (*atom).to_string()).collect(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct InductionTask {
    pub situation_ids: BTreeSet<String>,
    pub correct_decision_ids: BTreeSet<String>,
}

impl InductionTask {
    pub(crate) fn new(situations: &[&str], correct_decisions: &[&str]) -> Self {
        Self {
            situation_ids: situations.iter().map(|id| (*id).to_string()).collect(),
            correct_decision_ids: correct_decisions
                .iter()
                .map(|id| (*id).to_string())
                .collect(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct CandidateDiagnostic {
    pub hypothesis_id: String,
    pub weakness: usize,
    pub description_length: usize,
    pub is_model: bool,
    pub decisions_on_observed_task: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct WeaknessSelection {
    pub selected_hypothesis_id: String,
    pub weakness: usize,
    pub maximizing_hypothesis_ids: Vec<String>,
    pub candidates: Vec<CandidateDiagnostic>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum SelectionError {
    EmptyLanguage,
    DuplicateStatement(String),
    UnknownSituation(String),
    UnknownDecision(String),
    UnknownHypothesis(String),
    DecisionOutsideSituationExtension(String),
    NoValidHypothesis,
}

impl std::fmt::Display for SelectionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyLanguage => write!(f, "implementable language is empty"),
            Self::DuplicateStatement(id) => write!(f, "duplicate statement id: {id}"),
            Self::UnknownSituation(id) => write!(f, "unknown situation statement: {id}"),
            Self::UnknownDecision(id) => write!(f, "unknown correct decision statement: {id}"),
            Self::UnknownHypothesis(id) => write!(f, "unknown hypothesis statement: {id}"),
            Self::DecisionOutsideSituationExtension(id) => {
                write!(
                    f,
                    "correct decision is outside the task situation extension: {id}"
                )
            }
            Self::NoValidHypothesis => write!(f, "no candidate is a model of the observed task"),
        }
    }
}

/// Select `arg max |Z_h|` among candidates satisfying
/// `Z_S ∩ Z_h = D` in the supplied finite language.
pub(crate) fn select_weakest_valid(
    language: &[Statement],
    task: &InductionTask,
    candidate_ids: &[&str],
) -> Result<WeaknessSelection, SelectionError> {
    if language.is_empty() {
        return Err(SelectionError::EmptyLanguage);
    }

    let mut by_id = BTreeMap::new();
    for statement in language {
        if by_id.insert(statement.id.clone(), statement).is_some() {
            return Err(SelectionError::DuplicateStatement(statement.id.clone()));
        }
    }

    for situation_id in &task.situation_ids {
        if !by_id.contains_key(situation_id) {
            return Err(SelectionError::UnknownSituation(situation_id.clone()));
        }
    }
    for decision_id in &task.correct_decision_ids {
        if !by_id.contains_key(decision_id) {
            return Err(SelectionError::UnknownDecision(decision_id.clone()));
        }
    }

    let situation_extension = task
        .situation_ids
        .iter()
        .flat_map(|id| extension_ids(by_id[id], &by_id))
        .collect::<BTreeSet<_>>();
    for decision_id in &task.correct_decision_ids {
        if !situation_extension.contains(decision_id) {
            return Err(SelectionError::DecisionOutsideSituationExtension(
                decision_id.clone(),
            ));
        }
    }

    let mut diagnostics = Vec::new();
    for candidate_id in candidate_ids.iter().copied().collect::<BTreeSet<_>>() {
        let Some(candidate) = by_id.get(candidate_id) else {
            return Err(SelectionError::UnknownHypothesis(candidate_id.to_string()));
        };
        let extension = extension_ids(candidate, &by_id);
        let decisions_on_observed_task = situation_extension
            .intersection(&extension)
            .cloned()
            .collect::<BTreeSet<_>>();
        diagnostics.push(CandidateDiagnostic {
            hypothesis_id: candidate_id.to_string(),
            weakness: extension.len(),
            description_length: candidate.atoms.len(),
            is_model: decisions_on_observed_task == task.correct_decision_ids,
            decisions_on_observed_task: decisions_on_observed_task.into_iter().collect(),
        });
    }

    let weakness = diagnostics
        .iter()
        .filter(|candidate| candidate.is_model)
        .map(|candidate| candidate.weakness)
        .max()
        .ok_or(SelectionError::NoValidHypothesis)?;
    let maximizing_hypothesis_ids = diagnostics
        .iter()
        .filter(|candidate| candidate.is_model && candidate.weakness == weakness)
        .map(|candidate| candidate.hypothesis_id.clone())
        .collect::<Vec<_>>();
    let selected_hypothesis_id = maximizing_hypothesis_ids
        .first()
        .cloned()
        .ok_or(SelectionError::NoValidHypothesis)?;

    Ok(WeaknessSelection {
        selected_hypothesis_id,
        weakness,
        maximizing_hypothesis_ids,
        candidates: diagnostics,
    })
}

fn extension_ids(
    hypothesis: &Statement,
    language: &BTreeMap<String, &Statement>,
) -> BTreeSet<String> {
    language
        .values()
        .filter(|statement| statement.atoms.is_superset(&hypothesis.atoms))
        .map(|statement| statement.id.clone())
        .collect()
}

pub(crate) struct SelectedProposalTemplate {
    pub target_surface: &'static str,
    pub patch_kind: &'static str,
    pub patch: Value,
}

struct TemplateSpec {
    target_surface: &'static str,
    patch_kind: &'static str,
    necessary_invariant_rule: &'static str,
    observed_mode_only_rule: &'static str,
}

/// Select a built-in self-improvement rule through a small, explicit decision
/// language. This is the only production path that claims a computed weakness
/// value. Free-text optimizer proposals have no enumerable extension and must
/// not be ranked by their length.
///
/// Production calls [`select_proposal_template_excluding`] directly, since it
/// always has a refuted set to honour; this unfiltered form is retained for the
/// tests that pin the no-refutation baseline.
#[cfg(test)]
pub(crate) fn select_proposal_template(failure_class: &str) -> SelectedProposalTemplate {
    select_proposal_template_excluding(failure_class, &BTreeSet::new())
        .expect("an empty refuted set always leaves the full candidate ladder")
}

/// `select_proposal_template`, minus every candidate whose rule text this
/// failure class has already refuted.
///
/// The curated language admits exactly two valid models per class —
/// `necessary_invariant`, then the narrower `observed_mode_only` — so this is a
/// two-rung ladder. `None` means both rungs are spent: no built-in rule is left
/// that the loop has not already tried and lost, and the caller must propose
/// nothing rather than re-emit a rule already known to be dead.
pub(crate) fn select_proposal_template_excluding(
    failure_class: &str,
    refuted_rules: &BTreeSet<String>,
) -> Option<SelectedProposalTemplate> {
    let spec = match failure_class {
        "schema_mismatch" => TemplateSpec {
            target_surface: "tool_description",
            patch_kind: "json_schema_guardrail",
            necessary_invariant_rule: "Before invoking a tool, validate its arguments against the tool's declared schema and stop on mismatch.",
            observed_mode_only_rule: "Before invoking a tool, enumerate required keys in alphabetical order, reject every optional key, and stop on mismatch.",
        },
        "format_error" => TemplateSpec {
            target_surface: "prompt_instruction",
            patch_kind: "format_contract",
            necessary_invariant_rule: "Satisfy the output contract declared by the current task and verify the result against that contract before returning it.",
            observed_mode_only_rule: "Always emit minified JSON with a fixed example and stop token, regardless of the task's declared output contract.",
        },
        "context_missing" => TemplateSpec {
            target_surface: "skill_markdown",
            patch_kind: "context_fetch_playbook",
            necessary_invariant_rule: "Fetch the context sources required by the current task before drawing a conclusion, and stop if required evidence remains unavailable.",
            observed_mode_only_rule: "Always fetch llm-context and every workspace pointer before solving, even when the task names a different sufficient source.",
        },
        "policy_or_permission" => TemplateSpec {
            target_surface: "prompt_instruction",
            patch_kind: "policy_guardrail",
            necessary_invariant_rule: "When an action is denied, follow the governing approval or safe-fallback path and do not repeat the denied action unchanged.",
            observed_mode_only_rule: "When any action is denied, always request owner approval and never use a declared safe fallback.",
        },
        "tool_runtime" => TemplateSpec {
            target_surface: "skill_markdown",
            patch_kind: "retry_and_fallback",
            necessary_invariant_rule: "Use the tool's bounded recovery contract after a transient failure, then surface the blocker if no declared recovery path succeeds.",
            observed_mode_only_rule: "Retry every failed tool exactly twice with a fixed delay before considering any declared fallback.",
        },
        _ => TemplateSpec {
            target_surface: "prompt_instruction",
            patch_kind: "instruction_refinement",
            necessary_invariant_rule: "Verify the result against the current task's acceptance criteria before returning it, and disclose any criterion that remains unproven.",
            observed_mode_only_rule: "Always use a numbered step-by-step checklist before every answer, even when a direct deterministic verifier is available.",
        },
    };

    let rule_for = |hypothesis_id: &str| match hypothesis_id {
        "necessary_invariant" => spec.necessary_invariant_rule,
        "observed_mode_only" => spec.observed_mode_only_rule,
        _ => UNCONSTRAINED_RULE,
    };
    // Order is the ladder: the receipt below records which rungs were dropped so
    // a narrower selected rule is traceable to the refutations that forced it.
    let (remaining_ids, excluded_ids): (Vec<&str>, Vec<&str>) =
        ["unconstrained", "necessary_invariant", "observed_mode_only"]
            .into_iter()
            .partition(|id| !refuted_rules.contains(rule_for(id)));
    if remaining_ids.is_empty() {
        return None;
    }

    let language = curated_template_language(failure_class);
    let task = InductionTask::new(
        &["observed_failure_situation"],
        &["correct_primary", "correct_alternative"],
    );
    let selection = select_weakest_valid(&language, &task, &remaining_ids);

    let candidate_rules = json!({
        "unconstrained": UNCONSTRAINED_RULE,
        "necessary_invariant": spec.necessary_invariant_rule,
        "observed_mode_only": spec.observed_mode_only_rule,
    });
    let (selected_rule, selection_receipt) = match selection {
        // Every remaining rung was refuted out from under the selector: the
        // built-in ladder is spent for this class. Emitting the historical
        // `necessary_invariant` fallback here would hand back the very rule the
        // exclusion set exists to suppress.
        Err(SelectionError::NoValidHypothesis) if !excluded_ids.is_empty() => return None,
        Ok(selection) => {
            let selected_rule = rule_for(selection.selected_hypothesis_id.as_str());
            (
                selected_rule,
                json!({
                    "status": "selected",
                    "method": "maximum_extension_cardinality",
                    "paper": PAPER_ID,
                    "language_version": TEMPLATE_LANGUAGE_VERSION,
                    "language_statement_count": language.len(),
                    "selected_hypothesis_id": selection.selected_hypothesis_id,
                    "weakness": selection.weakness,
                    "maximizing_hypothesis_ids": selection.maximizing_hypothesis_ids,
                    "candidates": selection.candidates,
                "candidate_rules": candidate_rules,
                "excluded_refuted_hypothesis_ids": excluded_ids,
                "authority": "proposal_ranking_only",
                "selection_scope": "curated_finite_language",
                "generalization_claim": "none_without_validated_parent_task_prior",
                "uniform_parent_task_distribution_assumed": false,
                }),
            )
        }
        Err(error) => {
            // The language itself is broken, so weakness ranking is unavailable.
            // Fall back down the ladder in preference order, still skipping
            // refuted rungs; with no refutations this is the historical
            // `necessary_invariant` fallback unchanged.
            let fallback_rule = ["necessary_invariant", "observed_mode_only"]
                .into_iter()
                .map(rule_for)
                .find(|rule| !refuted_rules.contains(*rule))?;
            (
                fallback_rule,
                json!({
                    "status": "invalid_builtin_language",
                    "paper": PAPER_ID,
                    "language_version": TEMPLATE_LANGUAGE_VERSION,
                    "error": error.to_string(),
                    "candidate_rules": candidate_rules,
                    "excluded_refuted_hypothesis_ids": excluded_ids,
                    "authority": "none",
                    "selection_scope": "none",
                    "generalization_claim": "none",
                }),
            )
        }
    };

    Some(SelectedProposalTemplate {
        target_surface: spec.target_surface,
        patch_kind: spec.patch_kind,
        patch: json!({
            "rule": selected_rule,
            "source": "curated_finite_language",
            "failure_class": failure_class,
            "hypothesis_selection": selection_receipt,
        }),
    })
}

fn curated_template_language(failure_class: &str) -> Vec<Statement> {
    let situation_atom = format!("situation:{failure_class}");
    let statement = |id: &str, atoms: &[&str]| Statement::new(id, atoms);
    vec![
        Statement::new("observed_failure_situation", &[&situation_atom]),
        Statement::new(
            "correct_primary",
            &[
                &situation_atom,
                "outcome:correct",
                "mode:observed",
                "variant:primary",
            ],
        ),
        Statement::new(
            "correct_alternative",
            &[
                &situation_atom,
                "outcome:correct",
                "mode:observed",
                "variant:alternative",
            ],
        ),
        Statement::new(
            "incorrect_decision",
            &[&situation_atom, "outcome:incorrect"],
        ),
        statement(
            "future_correct_decision",
            &["outcome:correct", "mode:future"],
        ),
        statement("unconstrained", &[]),
        statement("necessary_invariant", &["outcome:correct"]),
        statement("observed_mode_only", &["outcome:correct", "mode:observed"]),
    ]
}

pub(crate) fn unscored_free_text_receipt() -> Value {
    json!({
        "status": "not_computed",
        "method": "maximum_extension_cardinality",
        "paper": PAPER_ID,
        "reason": "free-text proposal has no server-enumerated implementable language or extension",
        "authority": "none",
        "generalization_claim": "none",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(values: &[&str]) -> BTreeSet<String> {
        values.iter().map(|value| (*value).to_string()).collect()
    }

    #[test]
    fn selects_maximum_extension_among_models_and_rejects_broader_non_model() {
        let language = curated_template_language("schema_mismatch");
        let task = InductionTask::new(
            &["observed_failure_situation"],
            &["correct_primary", "correct_alternative"],
        );
        let selected = select_weakest_valid(
            &language,
            &task,
            &["observed_mode_only", "unconstrained", "necessary_invariant"],
        )
        .expect("curated language is valid");

        assert_eq!(selected.selected_hypothesis_id, "necessary_invariant");
        let unconstrained = selected
            .candidates
            .iter()
            .find(|candidate| candidate.hypothesis_id == "unconstrained")
            .expect("unconstrained diagnostic");
        let selected_diagnostic = selected
            .candidates
            .iter()
            .find(|candidate| candidate.hypothesis_id == "necessary_invariant")
            .expect("selected diagnostic");
        assert!(unconstrained.weakness > selected_diagnostic.weakness);
        assert!(!unconstrained.is_model, "weakness never overrides validity");
        assert!(selected_diagnostic.is_model);
    }

    #[test]
    fn description_length_does_not_drive_selection() {
        // The paper's Proposition 3 counterexample, completed with the situation
        // and hypothesis statements required by Definitions 2–3.
        let language = vec![
            Statement::new("s_ab", &["a", "b"]),
            Statement::new("s_eb", &["e", "b"]),
            Statement::new("d1", &["a", "b", "c", "d", "j", "k", "z"]),
            Statement::new("d2", &["e", "b", "c", "d", "k"]),
            Statement::new("d3", &["a", "f", "c", "d", "j"]),
            Statement::new("d4", &["e", "b", "g", "d", "j", "k", "z"]),
            Statement::new("d5", &["a", "f", "c", "h", "j", "k"]),
            Statement::new("d6", &["e", "f", "g", "h", "j", "k"]),
            Statement::new("h_short", &["z"]),
            Statement::new("h_weak", &["j", "k"]),
        ];
        let task = InductionTask {
            situation_ids: ids(&["s_ab", "s_eb"]),
            correct_decision_ids: ids(&["d1", "d4"]),
        };
        let selected = select_weakest_valid(&language, &task, &["h_short", "h_weak"])
            .expect("both candidates model the child task");

        assert_eq!(selected.selected_hypothesis_id, "h_weak");
        let short = selected
            .candidates
            .iter()
            .find(|candidate| candidate.hypothesis_id == "h_short")
            .unwrap();
        let weak = selected
            .candidates
            .iter()
            .find(|candidate| candidate.hypothesis_id == "h_weak")
            .unwrap();
        assert_eq!((short.description_length, weak.description_length), (1, 2));
        assert!(weak.weakness > short.weakness);
        assert!(short.is_model && weak.is_model);
    }

    #[test]
    fn built_in_template_persists_bounded_selection_receipt() {
        let template = select_proposal_template("context_missing");
        let receipt = &template.patch["hypothesis_selection"];
        assert_eq!(receipt["status"], "selected");
        assert_eq!(receipt["selected_hypothesis_id"], "necessary_invariant");
        assert_eq!(receipt["authority"], "proposal_ranking_only");
        assert_eq!(receipt["uniform_parent_task_distribution_assumed"], false);
        assert_eq!(
            template.patch["rule"],
            receipt["candidate_rules"]["necessary_invariant"]
        );
        assert!(
            template.patch["rule"]
                .as_str()
                .unwrap()
                .contains("required by the current task")
        );
    }

    #[test]
    fn a_refuted_rung_is_skipped_and_the_exclusion_is_receipted() {
        let top_rule = select_proposal_template("tool_runtime").patch["rule"]
            .as_str()
            .expect("top rung rule")
            .to_string();

        let refuted = BTreeSet::from([top_rule.clone()]);
        let next = select_proposal_template_excluding("tool_runtime", &refuted)
            .expect("the narrower rung remains available");

        assert_ne!(next.patch["rule"].as_str().unwrap(), top_rule);
        let receipt = &next.patch["hypothesis_selection"];
        assert_eq!(receipt["selected_hypothesis_id"], "observed_mode_only");
        assert_eq!(
            receipt["excluded_refuted_hypothesis_ids"],
            json!(["necessary_invariant"]),
            "a narrower selected rule must be traceable to the refutation that forced it"
        );
    }

    #[test]
    fn an_exhausted_ladder_yields_no_template() {
        let mut refuted = BTreeSet::new();
        let first = select_proposal_template("tool_runtime");
        refuted.insert(first.patch["rule"].as_str().unwrap().to_string());
        let second = select_proposal_template_excluding("tool_runtime", &refuted)
            .expect("second rung must exist");
        refuted.insert(second.patch["rule"].as_str().unwrap().to_string());

        assert!(
            select_proposal_template_excluding("tool_runtime", &refuted).is_none(),
            "both rungs refuted must yield no template rather than a known-dead rule"
        );
    }

    #[test]
    fn free_text_proposals_do_not_manufacture_a_weakness_score() {
        let receipt = unscored_free_text_receipt();
        assert_eq!(receipt["status"], "not_computed");
        assert_eq!(receipt["authority"], "none");
        assert_eq!(receipt["generalization_claim"], "none");
        assert!(receipt.get("weakness").is_none());
    }

    #[test]
    fn malformed_task_fails_closed() {
        let error = select_weakest_valid(
            &[Statement::new("known", &["x"])],
            &InductionTask::new(&["missing"], &["known"]),
            &["known"],
        )
        .expect_err("unknown situation must be rejected");
        assert_eq!(error, SelectionError::UnknownSituation("missing".into()));
    }
}
