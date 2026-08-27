//! Deferred (trajectory-grounded) compaction: plan at the soft threshold,
//! keep executing on the original context, validate the candidate summary
//! against the agent's actual next steps, then install through the gate.
//!
//! Design: `claudedocs/DEFERRED_VALIDATION_AND_ACON_COMPACTION_DESIGN.md`
//! (bead `hsm-lcm-frontier-compaction-08o5.1`). The literature analogue is
//! Slipstream-style asynchronous compaction with post-hoc validation; the
//! validator here is deliberately deterministic — no judge model.
//!
//! State machine (driven by the host between model steps):
//!
//! ```text
//! Idle → (should_compact) → Pending → (K observed steps) → validate
//!   validate: clean → gate admit → install   (ValidationMode::Deferred)
//!             miss  → repair once → Pending  (re-validated next tick)
//!             miss after repair   → Refused  (candidate dropped)
//! force(): plan-if-needed, repair best-effort, install (ValidationMode::Forced)
//! ```
//!
//! Authority is unchanged: a validation pass never bypasses the
//! [`CompactionGate`], and [`ContextManager::apply_compaction`] still fails
//! closed on a refused decision. Validation evidence travels next to the
//! [`CompactionReceipt`] in [`DeferredOutcome::Installed`]; the integration
//! layer persists both in the ledger receipt.
//!
//! The validator's miss test: a reference (path-like token) that the agent's
//! observed steps actually used, which occurs in the to-be-summarized window
//! but in none of what would survive installation *as planned* (summary,
//! retained messages, canonical context, the recent tail snapshotted at plan
//! time). Observed steps are excluded from that corpus on purpose — they had
//! the full window available; the question is whether the summary alone
//! would have supported them.

use serde::{Deserialize, Serialize};

use crate::{
    estimate::is_model_generated,
    manager::{
        CompactionGate, CompactionPlan, CompactionReceipt, ContextManager, GateMarker, GateProposal,
    },
    transcript::{OutputPart, TranscriptItem},
};

/// Configuration for the deferred lane.
#[derive(Clone, Debug)]
pub struct DeferredConfig {
    /// Model-generated items (assistant messages or tool calls) that must be
    /// observed after planning before validation runs.
    pub validation_observation_turns: usize,
}

impl Default for DeferredConfig {
    fn default() -> Self {
        Self {
            validation_observation_turns: 2,
        }
    }
}

/// Host-supplied synthesis for a planned compaction. Summaries stay outside
/// this crate (no LLM calls here); Company OS binds this to the LCM
/// deterministic summarizer and marker inventory.
pub trait SummaryProvider {
    /// Deterministic summary text for the plan's summarized window.
    fn summarize(&self, plan: &CompactionPlan) -> String;
    /// Evidence markers the gate must see (LCM: `inventory_markers`).
    fn inventory(&self, plan: &CompactionPlan) -> Vec<GateMarker>;
    /// Opaque rollback pointer minted by the integration layer.
    fn rollback_pointer(&self, plan: &CompactionPlan) -> String;
}

/// How the installed compaction was validated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValidationMode {
    /// Installed after the configured observation window.
    Deferred,
    /// Installed by [`DeferredCompactor::force`] (hard threshold).
    Forced,
}

/// Validation evidence carried alongside the compaction receipt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidationReport {
    pub mode: ValidationMode,
    /// Model-generated items observed between planning and installation.
    pub observed_turns: usize,
    /// Misses found by the last validation pass (empty on a clean install).
    pub misses: Vec<String>,
    /// Whether a targeted repair widened the summary before installation.
    pub repaired: bool,
}

/// One tick's outcome. `Installed` and `Refused` terminate the candidate;
/// `Planned`/`Observing`/`Repaired` leave it pending.
#[derive(Clone, Debug, PartialEq)]
pub enum DeferredOutcome {
    /// Below the compaction threshold and nothing pending.
    Idle,
    /// Threshold crossed but the manager cannot produce a plan yet.
    NotPlannable,
    /// A candidate was planned this tick; execution continues uncompacted.
    Planned,
    /// Candidate pending; not enough observed model steps to validate.
    Observing { observed_turns: usize },
    /// Validation found misses; the summary was widened once. Still pending.
    Repaired { misses: Vec<String> },
    /// Gate-admitted and installed. History now contains the summary.
    Installed {
        receipt: CompactionReceipt,
        validation: ValidationReport,
    },
    /// Candidate dropped: gate refusal or a post-repair validation failure.
    /// History is untouched.
    Refused { reason: String },
    /// Candidate dropped because the planned window no longer matches the
    /// live history. History is untouched; the next tick re-plans.
    Invalidated,
}

struct PendingCandidate {
    plan: CompactionPlan,
    summary: String,
    markers: Vec<GateMarker>,
    planned_at_item_count: usize,
    rollback_pointer: String,
    repaired: bool,
}

/// Driver for the deferred lane. Owns only the pending candidate; the
/// transcript stays in the [`ContextManager`].
#[derive(Default)]
pub struct DeferredCompactor {
    config: DeferredConfig,
    candidate: Option<PendingCandidate>,
}

impl DeferredCompactor {
    pub fn new(config: DeferredConfig) -> Self {
        Self {
            config,
            candidate: None,
        }
    }

    pub fn has_pending(&self) -> bool {
        self.candidate.is_some()
    }

    /// Drops the pending candidate. Hosts call this after any external
    /// history mutation (e.g. `trim_tool_outputs_to_fit_window`).
    pub fn invalidate(&mut self) {
        self.candidate = None;
    }

    /// Normal drive: plan at the threshold, observe, validate, install.
    pub fn tick(
        &mut self,
        manager: &mut ContextManager,
        gate: &dyn CompactionGate,
        provider: &dyn SummaryProvider,
    ) -> DeferredOutcome {
        if self.candidate.is_none() {
            if !manager.should_compact() {
                return DeferredOutcome::Idle;
            }
            return self.plan(manager, provider);
        }
        let Some(observed_turns) = self.check_pending(manager) else {
            return DeferredOutcome::Invalidated;
        };
        if observed_turns < self.config.validation_observation_turns {
            return DeferredOutcome::Observing { observed_turns };
        }
        self.validate_and_settle(manager, gate, ValidationMode::Deferred, observed_turns)
    }

    /// Hard-threshold drive: plan if needed, repair best-effort, install now.
    pub fn force(
        &mut self,
        manager: &mut ContextManager,
        gate: &dyn CompactionGate,
        provider: &dyn SummaryProvider,
    ) -> DeferredOutcome {
        if self.candidate.is_none() {
            match self.plan(manager, provider) {
                DeferredOutcome::Planned => {}
                other => return other,
            }
        }
        let Some(observed_turns) = self.check_pending(manager) else {
            return DeferredOutcome::Invalidated;
        };
        self.validate_and_settle(manager, gate, ValidationMode::Forced, observed_turns)
    }

    fn plan(
        &mut self,
        manager: &ContextManager,
        provider: &dyn SummaryProvider,
    ) -> DeferredOutcome {
        let Some(plan) = manager.plan_compaction() else {
            return DeferredOutcome::NotPlannable;
        };
        let summary = provider.summarize(&plan);
        let markers = provider.inventory(&plan);
        let rollback_pointer = provider.rollback_pointer(&plan);
        self.candidate = Some(PendingCandidate {
            planned_at_item_count: manager.items().len(),
            plan,
            summary,
            markers,
            rollback_pointer,
            repaired: false,
        });
        DeferredOutcome::Planned
    }

    /// Verifies the planned window still prefixes the live history and
    /// returns the observed model-step count. `None` means the candidate
    /// drifted and was dropped — the caller reports `Invalidated`.
    fn check_pending(&mut self, manager: &ContextManager) -> Option<usize> {
        let candidate = self
            .candidate
            .as_ref()
            .expect("candidate checked by caller");
        let cut = candidate.plan.summarized.len();
        let items = manager.items();
        if items.len() < candidate.planned_at_item_count
            || items[..cut] != candidate.plan.summarized[..]
        {
            self.candidate = None;
            return None;
        }
        let observed = &items[candidate.planned_at_item_count..];
        Some(
            observed
                .iter()
                .filter(|item| is_model_generated(item))
                .count(),
        )
    }

    fn validate_and_settle(
        &mut self,
        manager: &mut ContextManager,
        gate: &dyn CompactionGate,
        mode: ValidationMode,
        observed_turns: usize,
    ) -> DeferredOutcome {
        let candidate = self
            .candidate
            .as_mut()
            .expect("candidate checked by caller");
        let observed = &manager.items()[candidate.planned_at_item_count..];
        let misses = trajectory_misses(&candidate.plan, &candidate.summary, observed);

        if !misses.is_empty() {
            if candidate.repaired && mode == ValidationMode::Deferred {
                self.candidate = None;
                return DeferredOutcome::Refused {
                    reason: format!(
                        "validation failed after repair; missed: {}",
                        misses.join(", ")
                    ),
                };
            }
            candidate.summary.push_str("\n[Recovered evidence]");
            for miss in &misses {
                candidate.summary.push_str("\n- ");
                candidate.summary.push_str(miss);
            }
            candidate.repaired = true;
            if mode == ValidationMode::Deferred {
                return DeferredOutcome::Repaired { misses };
            }
            // Forced: the repair is best-effort; fall through and install.
        }

        let candidate = self.candidate.take().expect("candidate present");
        let proposal = GateProposal {
            summary: candidate.summary.clone(),
            preserved_recent_turns: candidate.plan.preserved_recent_turns,
            summarized_items: candidate.plan.summarized.len(),
            rollback_pointer: candidate.rollback_pointer.clone(),
        };
        let decision = gate.admit(&candidate.markers, &proposal);
        if !decision.admitted {
            return DeferredOutcome::Refused {
                reason: decision
                    .refusal_reason
                    .unwrap_or_else(|| "gate refused without a reason".to_owned()),
            };
        }
        // Refresh the recent tail so items recorded during observation
        // survive installation; the plan's snapshot predates them.
        let mut plan = candidate.plan;
        let cut = plan.summarized.len();
        plan.recent = manager.items()[cut..].to_vec();
        match manager.apply_compaction(&plan, &candidate.summary, decision) {
            Ok(receipt) => DeferredOutcome::Installed {
                receipt,
                validation: ValidationReport {
                    mode,
                    observed_turns,
                    misses,
                    repaired: candidate.repaired,
                },
            },
            Err(err) => DeferredOutcome::Refused {
                reason: err.to_string(),
            },
        }
    }
}

/// Path-like references used by the observed steps that occur in the
/// summarized window but in none of what would survive installation as
/// planned. Deterministic; deduplicated in first-seen order.
fn trajectory_misses(
    plan: &CompactionPlan,
    summary: &str,
    observed: &[TranscriptItem],
) -> Vec<String> {
    let window_text = items_text(&plan.summarized);
    let mut corpus = String::new();
    corpus.push_str(summary);
    corpus.push('\n');
    corpus.push_str(&items_text(&plan.retained));
    corpus.push_str(&items_text(&plan.canonical_context));
    corpus.push_str(&items_text(&plan.recent));
    text_trajectory_misses(&window_text, &corpus, &items_text(observed))
}

/// Text-level core of the trajectory validator, reusable by other compaction
/// lanes (the monolith's LCM DAG lane drives it with node text). A miss is a
/// path-like token the observed trajectory used that occurs in the
/// to-be-summarized window text but not in the preserved corpus.
/// Deterministic; deduplicated in first-seen order.
pub fn text_trajectory_misses(
    window_text: &str,
    preserved_corpus: &str,
    observed_text: &str,
) -> Vec<String> {
    let mut misses: Vec<String> = Vec::new();
    for token in path_tokens(observed_text) {
        if window_text.contains(&token)
            && !preserved_corpus.contains(&token)
            && !misses.iter().any(|m| m == &token)
        {
            misses.push(token);
        }
    }
    misses
}

fn items_text(items: &[TranscriptItem]) -> String {
    let mut text = String::new();
    for item in items {
        text.push_str(&item_text(item));
        text.push('\n');
    }
    text
}

fn item_text(item: &TranscriptItem) -> String {
    match item {
        TranscriptItem::Message { content, .. } => content.clone(),
        TranscriptItem::ToolCall {
            name, arguments, ..
        } => format!("{name} {arguments}"),
        TranscriptItem::ToolOutput { parts, .. } => parts
            .iter()
            .filter_map(|part| match part {
                OutputPart::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
        TranscriptItem::Compaction { summary } => summary.clone(),
    }
}

/// Whitespace-split tokens, trimmed of surrounding punctuation, that look
/// like path references (contain `/`, at least 3 chars).
fn path_tokens(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(|raw| raw.trim_matches(|c: char| "\"'`,()[]{}<>:;!?".contains(c)))
        .filter(|token| token.len() >= 3 && token.contains('/'))
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manager::{ContextConfig, GateDecision};

    struct AdmitAll;
    impl CompactionGate for AdmitAll {
        fn admit(&self, _markers: &[GateMarker], _proposal: &GateProposal) -> GateDecision {
            GateDecision {
                admitted: true,
                refusal_reason: None,
                receipt: serde_json::json!({"gate": "admit-all"}),
            }
        }
    }

    struct RefuseAll;
    impl CompactionGate for RefuseAll {
        fn admit(&self, _markers: &[GateMarker], _proposal: &GateProposal) -> GateDecision {
            GateDecision {
                admitted: false,
                refusal_reason: Some("test refusal".into()),
                receipt: serde_json::Value::Null,
            }
        }
    }

    /// Fixed summary text; the tests choose it to include or omit window
    /// references deliberately.
    struct FixedSummary(&'static str);
    impl SummaryProvider for FixedSummary {
        fn summarize(&self, _plan: &CompactionPlan) -> String {
            self.0.to_owned()
        }
        fn inventory(&self, _plan: &CompactionPlan) -> Vec<GateMarker> {
            Vec::new()
        }
        fn rollback_pointer(&self, _plan: &CompactionPlan) -> String {
            "test-leaf".to_owned()
        }
    }

    /// Window is always over budget so `should_compact` is immediately true.
    fn eager_config() -> ContextConfig {
        ContextConfig {
            context_window_tokens: 1,
            compact_at_percent: 1,
            ..ContextConfig::default()
        }
    }

    fn manager_with_turns(turns: usize) -> ContextManager {
        let mut manager = ContextManager::new(eager_config());
        let mut items = Vec::new();
        for index in 0..turns {
            items.push(TranscriptItem::user(format!("question {index}")));
            items.push(TranscriptItem::assistant(format!("answer {index}")));
        }
        manager.record_items(items);
        manager
    }

    fn contains_compaction(manager: &ContextManager) -> bool {
        manager
            .items()
            .iter()
            .any(|item| matches!(item, TranscriptItem::Compaction { .. }))
    }

    #[test]
    fn plans_observes_then_installs_clean_candidate() {
        let mut manager = manager_with_turns(5);
        let mut compactor = DeferredCompactor::default();
        let provider = FixedSummary("clean summary");

        assert_eq!(
            compactor.tick(&mut manager, &AdmitAll, &provider),
            DeferredOutcome::Planned
        );
        assert!(!contains_compaction(&manager), "planning must not install");
        assert_eq!(
            compactor.tick(&mut manager, &AdmitAll, &provider),
            DeferredOutcome::Observing { observed_turns: 0 }
        );

        manager.record_items([
            TranscriptItem::assistant("working on it"),
            TranscriptItem::assistant("done"),
        ]);
        let outcome = compactor.tick(&mut manager, &AdmitAll, &provider);
        let DeferredOutcome::Installed { validation, .. } = outcome else {
            panic!("expected install, got {outcome:?}");
        };
        assert_eq!(validation.mode, ValidationMode::Deferred);
        assert_eq!(validation.observed_turns, 2);
        assert!(validation.misses.is_empty());
        assert!(!validation.repaired);
        assert!(contains_compaction(&manager));
        // Items recorded during observation survive installation.
        assert!(manager
            .items()
            .iter()
            .any(|item| item_text(item).contains("working on it")));
    }

    #[test]
    fn miss_repairs_once_then_installs() {
        let mut manager = manager_with_turns(2);
        manager.record_items([
            TranscriptItem::user("go"),
            TranscriptItem::assistant("found the bug in src/alpha/beta.rs"),
            TranscriptItem::user("thanks"),
            TranscriptItem::assistant("ok"),
            TranscriptItem::user("and follow up"),
            TranscriptItem::assistant("will do"),
        ]);
        let mut compactor = DeferredCompactor::default();
        let provider = FixedSummary("a summary that forgot the file");

        assert_eq!(
            compactor.tick(&mut manager, &AdmitAll, &provider),
            DeferredOutcome::Planned
        );
        manager.record_items([
            TranscriptItem::assistant("editing src/alpha/beta.rs now"),
            TranscriptItem::assistant("done"),
        ]);
        let outcome = compactor.tick(&mut manager, &AdmitAll, &provider);
        assert_eq!(
            outcome,
            DeferredOutcome::Repaired {
                misses: vec!["src/alpha/beta.rs".to_owned()],
            }
        );
        assert!(!contains_compaction(&manager), "repair must not install");

        let outcome = compactor.tick(&mut manager, &AdmitAll, &provider);
        let DeferredOutcome::Installed { validation, .. } = outcome else {
            panic!("expected install after repair, got {outcome:?}");
        };
        assert!(validation.repaired);
        assert!(validation.misses.is_empty());
        // The recovered evidence is in the installed summary.
        let summary = manager
            .items()
            .iter()
            .find_map(|item| match item {
                TranscriptItem::Compaction { summary } => Some(summary.clone()),
                _ => None,
            })
            .expect("compaction installed");
        assert!(summary.contains("src/alpha/beta.rs"));
    }

    #[test]
    fn second_validation_failure_refuses_and_replans() {
        let mut manager = manager_with_turns(2);
        manager.record_items([
            TranscriptItem::user("go"),
            TranscriptItem::assistant("targets are src/alpha/beta.rs and src/gamma/delta.rs"),
            TranscriptItem::user("go"),
            TranscriptItem::assistant("ok"),
            TranscriptItem::user("continue"),
            TranscriptItem::assistant("sure"),
        ]);
        let mut compactor = DeferredCompactor::default();
        let provider = FixedSummary("summary omitting both files");

        assert_eq!(
            compactor.tick(&mut manager, &AdmitAll, &provider),
            DeferredOutcome::Planned
        );
        manager.record_items([
            TranscriptItem::assistant("editing src/alpha/beta.rs"),
            TranscriptItem::assistant("step"),
        ]);
        assert!(matches!(
            compactor.tick(&mut manager, &AdmitAll, &provider),
            DeferredOutcome::Repaired { .. }
        ));
        // A new observed step needs evidence the repaired summary still lacks.
        manager.record_items([TranscriptItem::assistant("now editing src/gamma/delta.rs")]);
        let outcome = compactor.tick(&mut manager, &AdmitAll, &provider);
        assert!(
            matches!(outcome, DeferredOutcome::Refused { ref reason }
                if reason.contains("src/gamma/delta.rs")),
            "expected refusal, got {outcome:?}"
        );
        assert!(!contains_compaction(&manager), "refusal must not install");
        assert!(!compactor.has_pending());
        // The lane recovers: the next tick re-plans from scratch.
        assert_eq!(
            compactor.tick(&mut manager, &AdmitAll, &provider),
            DeferredOutcome::Planned
        );
    }

    #[test]
    fn gate_refusal_fails_closed() {
        let mut manager = manager_with_turns(5);
        let before = manager.items().to_vec();
        let mut compactor = DeferredCompactor::default();
        let provider = FixedSummary("summary");

        compactor.tick(&mut manager, &RefuseAll, &provider);
        manager.record_items([
            TranscriptItem::assistant("a"),
            TranscriptItem::assistant("b"),
        ]);
        let outcome = compactor.tick(&mut manager, &RefuseAll, &provider);
        assert_eq!(
            outcome,
            DeferredOutcome::Refused {
                reason: "test refusal".into(),
            }
        );
        // Original window untouched (the two observed items were appended).
        assert_eq!(&manager.items()[..before.len()], before.as_slice());
        assert!(!contains_compaction(&manager));
    }

    #[test]
    fn drifted_window_invalidates_candidate() {
        let mut planned_manager = manager_with_turns(5);
        let mut compactor = DeferredCompactor::default();
        let provider = FixedSummary("summary");
        assert_eq!(
            compactor.tick(&mut planned_manager, &AdmitAll, &provider),
            DeferredOutcome::Planned
        );
        // Same shape, different early content: the planned window no longer
        // prefixes the live history.
        let mut other_manager = ContextManager::new(eager_config());
        other_manager.record_items((0..5).flat_map(|index| {
            [
                TranscriptItem::user(format!("different {index}")),
                TranscriptItem::assistant(format!("reply {index}")),
            ]
        }));
        assert_eq!(
            compactor.tick(&mut other_manager, &AdmitAll, &provider),
            DeferredOutcome::Invalidated
        );
        assert!(!compactor.has_pending());
    }

    #[test]
    fn force_installs_without_observation() {
        let mut manager = manager_with_turns(5);
        let mut compactor = DeferredCompactor::default();
        let provider = FixedSummary("summary");

        let outcome = compactor.force(&mut manager, &AdmitAll, &provider);
        let DeferredOutcome::Installed { validation, .. } = outcome else {
            panic!("expected forced install, got {outcome:?}");
        };
        assert_eq!(validation.mode, ValidationMode::Forced);
        assert_eq!(validation.observed_turns, 0);
        assert!(contains_compaction(&manager));
    }

    #[test]
    fn forced_miss_repairs_best_effort_and_installs() {
        let mut manager = manager_with_turns(2);
        manager.record_items([
            TranscriptItem::user("go"),
            TranscriptItem::assistant("the fix belongs in src/alpha/beta.rs"),
            TranscriptItem::user("go"),
            TranscriptItem::assistant("going"),
            TranscriptItem::user("more"),
            TranscriptItem::assistant("done"),
        ]);
        let mut compactor = DeferredCompactor::default();
        let provider = FixedSummary("summary omitting the file");
        assert_eq!(
            compactor.tick(&mut manager, &AdmitAll, &provider),
            DeferredOutcome::Planned
        );
        manager.record_items([TranscriptItem::assistant("editing src/alpha/beta.rs")]);
        let outcome = compactor.force(&mut manager, &AdmitAll, &provider);
        let DeferredOutcome::Installed { validation, .. } = outcome else {
            panic!("expected forced install, got {outcome:?}");
        };
        assert_eq!(validation.mode, ValidationMode::Forced);
        assert!(validation.repaired);
        assert_eq!(validation.misses, vec!["src/alpha/beta.rs".to_owned()]);
    }

    #[test]
    fn below_threshold_is_idle_and_thin_history_not_plannable() {
        let mut roomy = ContextManager::new(ContextConfig::default());
        roomy.record_items([TranscriptItem::user("hi"), TranscriptItem::assistant("hey")]);
        let mut compactor = DeferredCompactor::default();
        let provider = FixedSummary("summary");
        assert_eq!(
            compactor.tick(&mut roomy, &AdmitAll, &provider),
            DeferredOutcome::Idle
        );

        let mut thin = manager_with_turns(2);
        assert_eq!(
            compactor.tick(&mut thin, &AdmitAll, &provider),
            DeferredOutcome::NotPlannable
        );
    }
}
