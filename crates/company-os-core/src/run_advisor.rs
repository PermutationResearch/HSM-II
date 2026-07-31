//! Advisor role decision core: whether a watcher model may speak, and what it
//! is allowed to say.
//!
//! Bead: `hsm-run-advisor-role-bqb`.
//!
//! # What this module is, and what it deliberately is not
//!
//! The advisor is a second model that follows a run's event stream and posts
//! prose notes — concerns, blockers, drift — into the run's channel. This
//! module is the pure decision layer: given a run's scope, an operator setting,
//! a budget, and what has already been said, it answers *may a note be emitted,
//! and is this note admissible*. It performs no I/O, calls no model, and writes
//! no channel message, so every rule below is testable without a live model or
//! database — the same split `wait_condition` and `step_policy` use.
//!
//! # The containment claim, stated honestly
//!
//! The bead's central invariant is "advice is prose in the channel, NEVER
//! control". It is worth being precise about which part of that a pure core can
//! actually enforce, because overstating it would be worse than not having it.
//!
//! **What is enforced structurally here.** [`AdvisoryNote`] has no action, no
//! target, and no command field. It carries a kind and a body and nothing else,
//! so there is no representation in which the advisor emits an instruction. A
//! note is also bound to exactly one `(company_id, run_id)` at construction and
//! [`AdvisorDecision`] refuses an event from any other scope, so an advisor
//! watching one run cannot produce a note attributed to another.
//!
//! **What is NOT enforced here, and must not be claimed.** Nothing in this
//! module inspects the prose for imperative language, and it should not: a
//! regex over natural language is security theatre, and a downstream consumer
//! that executes prose because it looked like an instruction is the actual
//! defect. Real containment is that the advisor principal holds no mutation
//! capability at all — that lives in the authority layer, not here.
//!
//! # Why the budget is spend-on-emit rather than a rate limit
//!
//! The acceptance asks for a per-run note budget. A time-based rate limit would
//! be the obvious reading, but it makes the advisor's cost unbounded over a long
//! run and its behaviour untestable without a clock. A monotonic per-run
//! allowance is bounded, deterministic, and reproduces exactly in a test:
//! [`AdvisorBudget`] counts notes actually emitted, and exhaustion is a terminal
//! state for that run rather than something that heals with time.
//!
//! # Why suppression is a reason, not a bool
//!
//! "The advisor said nothing" and "the advisor was silenced by policy" are
//! different facts, and the eval hook the acceptance asks for cannot score the
//! role without telling them apart. Every non-emission returns a
//! [`SuppressReason`], so a scored run can distinguish an advisor that had
//! nothing to add from one that ran out of budget on its third observation.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Largest advisory body accepted, in bytes.
///
/// The channel is append-only, so an unbounded body is permanent storage a
/// model chooses the size of. Two kilobytes is enough for a paragraph of
/// reasoning and far too small to paste a transcript into.
pub const ADVISORY_BODY_MAX_BYTES: usize = 2_000;

/// Default notes allowed per run when a company expresses no preference.
pub const DEFAULT_NOTES_PER_RUN: u32 = 8;

/// Largest per-run allowance an operator may configure. A budget is a cost
/// control; an unbounded one is not a budget.
pub const MAX_NOTES_PER_RUN: u32 = 64;

/// What an advisory note is about. Deliberately a closed set: an open-ended
/// "kind" string would let the advisor invent categories a scorer cannot
/// aggregate over.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdvisoryKind {
    /// Something looks wrong but the run can proceed.
    Concern,
    /// The run appears unable to make progress.
    Blocker,
    /// The run is doing something other than what it was asked to do.
    Drift,
}

impl AdvisoryKind {
    /// Stable token for receipts and eval aggregation.
    pub fn slug(self) -> &'static str {
        match self {
            Self::Concern => "concern",
            Self::Blocker => "blocker",
            Self::Drift => "drift",
        }
    }
}

/// The run an advisor is watching. A note can only ever be attributed to this
/// pair, which is what stops one advisor's output from landing on another run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdvisorScope {
    pub company_id: Uuid,
    pub run_id: Uuid,
}

impl AdvisorScope {
    pub fn new(company_id: Uuid, run_id: Uuid) -> Self {
        Self { company_id, run_id }
    }

    /// Whether an observed event belongs to this advisor's run.
    pub fn admits(&self, company_id: Uuid, run_id: Uuid) -> bool {
        self.company_id == company_id && self.run_id == run_id
    }
}

/// A bounded advisory note, bound to the run it was derived from.
///
/// There is no action, target, or command field, and that absence is the
/// design: the advisor has no representation in which to emit an instruction.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdvisoryNote {
    scope: AdvisorScope,
    kind: AdvisoryKind,
    body: String,
    /// Caller-supplied identity for "the thing this note is about", used to
    /// suppress restating the same concern every time the advisor looks.
    concern_key: String,
}

impl AdvisoryNote {
    /// Builds a note, rejecting anything the channel should not have to store.
    ///
    /// Bodies are trimmed first: a model that emits whitespace has said nothing,
    /// and storing it would spend budget on silence.
    pub fn new(
        scope: AdvisorScope,
        kind: AdvisoryKind,
        body: &str,
        concern_key: &str,
    ) -> Result<Self, AdvisoryRejection> {
        let body = body.trim();
        if body.is_empty() {
            return Err(AdvisoryRejection::EmptyBody);
        }
        if body.len() > ADVISORY_BODY_MAX_BYTES {
            return Err(AdvisoryRejection::BodyTooLong {
                bytes: body.len(),
                limit: ADVISORY_BODY_MAX_BYTES,
            });
        }
        let concern_key = concern_key.trim();
        if concern_key.is_empty() {
            return Err(AdvisoryRejection::EmptyConcernKey);
        }
        Ok(Self {
            scope,
            kind,
            body: body.to_string(),
            concern_key: concern_key.to_string(),
        })
    }

    pub fn scope(&self) -> AdvisorScope {
        self.scope
    }

    pub fn kind(&self) -> AdvisoryKind {
        self.kind
    }

    pub fn body(&self) -> &str {
        &self.body
    }

    pub fn concern_key(&self) -> &str {
        &self.concern_key
    }
}

/// Why a proposed note could not be built at all.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "rejection")]
pub enum AdvisoryRejection {
    EmptyBody,
    EmptyConcernKey,
    BodyTooLong { bytes: usize, limit: usize },
}

/// Per-run allowance. Monotonic: notes spend it and nothing refills it, so the
/// advisor's cost on a run is bounded no matter how long the run lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdvisorBudget {
    allowance: u32,
    spent: u32,
}

impl AdvisorBudget {
    /// Clamps to [`MAX_NOTES_PER_RUN`] rather than erroring: an operator who
    /// configures a huge allowance gets the ceiling, not a broken advisor.
    pub fn new(allowance: u32) -> Self {
        Self {
            allowance: allowance.min(MAX_NOTES_PER_RUN),
            spent: 0,
        }
    }

    pub fn remaining(&self) -> u32 {
        self.allowance.saturating_sub(self.spent)
    }

    pub fn is_exhausted(&self) -> bool {
        self.remaining() == 0
    }

    /// Records one emitted note. Saturating, so a caller that double-spends
    /// cannot wrap the counter back into having budget.
    pub fn spend(&mut self) {
        self.spent = self.spent.saturating_add(1);
    }
}

impl Default for AdvisorBudget {
    fn default() -> Self {
        Self::new(DEFAULT_NOTES_PER_RUN)
    }
}

/// Why the advisor did not speak. Distinct from "had nothing to say", because
/// the eval hook cannot score the role without telling those apart.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "suppressed")]
pub enum SuppressReason {
    /// The operator has the advisor turned off for this company.
    Disabled,
    /// The per-run allowance is spent.
    BudgetExhausted,
    /// The event belongs to a different run or company than this advisor watches.
    OutOfScope,
    /// This concern was already raised on this run.
    AlreadyRaised,
    /// The note could not be built.
    Rejected(AdvisoryRejection),
}

/// The decision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "decision")]
pub enum AdvisorDecision {
    Emit(AdvisoryNote),
    Suppress(SuppressReason),
}

impl AdvisorDecision {
    pub fn emitted(&self) -> Option<&AdvisoryNote> {
        match self {
            Self::Emit(note) => Some(note),
            Self::Suppress(_) => None,
        }
    }
}

/// Everything the advisor knows when it decides, gathered so the decision is a
/// pure function of it.
#[derive(Clone, Debug)]
pub struct AdvisorContext<'a> {
    pub scope: AdvisorScope,
    pub enabled: bool,
    pub budget: AdvisorBudget,
    /// Concern keys already raised on this run.
    pub raised: &'a [String],
}

/// Decides whether the advisor may post `proposal` about an event observed on
/// `(event_company_id, event_run_id)`.
///
/// Checks run cheapest-and-most-decisive first: an operator switch outranks a
/// budget, a budget outranks scope, and scope outranks content — so a caller
/// reading the reason gets the *governing* cause rather than whichever check
/// happened to be written first. Note construction is last because it is the
/// only step that inspects the model's output, and a disabled advisor should
/// not have its output examined at all.
pub fn decide(
    context: &AdvisorContext<'_>,
    event_company_id: Uuid,
    event_run_id: Uuid,
    proposal: AdvisoryProposal<'_>,
) -> AdvisorDecision {
    if !context.enabled {
        return AdvisorDecision::Suppress(SuppressReason::Disabled);
    }
    if context.budget.is_exhausted() {
        return AdvisorDecision::Suppress(SuppressReason::BudgetExhausted);
    }
    if !context.scope.admits(event_company_id, event_run_id) {
        return AdvisorDecision::Suppress(SuppressReason::OutOfScope);
    }
    let concern_key = proposal.concern_key.trim();
    if !concern_key.is_empty() && context.raised.iter().any(|seen| seen == concern_key) {
        return AdvisorDecision::Suppress(SuppressReason::AlreadyRaised);
    }
    match AdvisoryNote::new(
        context.scope,
        proposal.kind,
        proposal.body,
        proposal.concern_key,
    ) {
        Ok(note) => AdvisorDecision::Emit(note),
        Err(rejection) => AdvisorDecision::Suppress(SuppressReason::Rejected(rejection)),
    }
}

/// What the watcher model produced, before any of it is trusted.
#[derive(Clone, Copy, Debug)]
pub struct AdvisoryProposal<'a> {
    pub kind: AdvisoryKind,
    pub body: &'a str,
    pub concern_key: &'a str,
}

// ── Eval hook ────────────────────────────────────────────────────────────────
//
// The acceptance asks that advisor notes be "measurable against run outcomes so
// the role can be scored, not just vibes". Everything below is that hook, and it
// is built around one refusal: it does not score advice *quality*.
//
// A scorer cannot observe whether a note was correct, whether anyone read it, or
// whether the run would have failed without it. What it CAN observe is
// co-occurrence — what the advisor said, and how the run ended. Reporting that
// as a quality number would invent a measurement, and a fabricated metric is
// worse than none because it gets optimized against.
//
// So [`AdvisorScorecard`] reports facts, and [`AdvisorSignal`] is a small,
// explicitly-defined classification over those facts. The definitions are in the
// enum, not in a reader's head.

/// How a run ended, from the advisor's point of view. Only the distinction the
/// scorecard actually uses: a run that failed is the one where a raised blocker
/// is interesting.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunOutcome {
    Success,
    Failure,
    Cancelled,
}

/// What the advisor did on one run, and how that run ended.
///
/// Counts only. The interpretation is [`AdvisorSignal`], kept separate so a
/// consumer that disagrees with the classification can still use the facts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdvisorScorecard {
    pub outcome: RunOutcome,
    pub concerns: u32,
    pub blockers: u32,
    pub drifts: u32,
    /// Notes the advisor wanted to make but could not, because the per-run
    /// allowance was already spent. A high value here means the scorecard's
    /// other numbers are censored, not that the advisor was quiet.
    pub budget_suppressed: u32,
}

impl AdvisorScorecard {
    pub fn total_notes(&self) -> u32 {
        self.concerns
            .saturating_add(self.blockers)
            .saturating_add(self.drifts)
    }

    /// Whether the allowance cut the advisor off. When true, every other number
    /// here is a lower bound rather than a measurement.
    pub fn is_censored(&self) -> bool {
        self.budget_suppressed > 0
    }

    /// The classification. See [`AdvisorSignal`] for what each case means and,
    /// more importantly, what it does not.
    pub fn signal(&self) -> AdvisorSignal {
        let spoke = self.total_notes() > 0;
        match (self.outcome, spoke) {
            (RunOutcome::Failure, true) if self.blockers > 0 => AdvisorSignal::FlaggedThenFailed,
            (RunOutcome::Failure, true) => AdvisorSignal::SpokeThenFailed,
            (RunOutcome::Failure, false) => AdvisorSignal::SilentThenFailed,
            (_, true) => AdvisorSignal::SpokeWithoutFailure,
            (_, false) => AdvisorSignal::Silent,
        }
    }
}

/// A co-occurrence classification, NOT a verdict on the advice.
///
/// Every variant describes what was observed, and each carries the same caveat:
/// none of them establishes that the advisor was right, that anyone acted on a
/// note, or that a note changed the outcome. Aggregate them across many runs to
/// see whether the role is worth its cost; do not read a single run's signal as
/// a grade.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdvisorSignal {
    /// Raised at least one blocker and the run then failed. The most
    /// interesting case, and still only correlation: the advisor may have named
    /// an unrelated problem.
    FlaggedThenFailed,
    /// Spoke, but raised no blocker, and the run failed. Either the concern was
    /// the wrong severity or the failure was elsewhere.
    SpokeThenFailed,
    /// Said nothing and the run failed. A missed signal — or a failure nothing
    /// observable predicted.
    SilentThenFailed,
    /// Spoke on a run that did not fail. Possibly noise, possibly a warning
    /// someone acted on. Indistinguishable from here, and labelling it "noise"
    /// would be exactly the fabricated judgement this type avoids.
    SpokeWithoutFailure,
    /// Said nothing on a run that did not fail.
    Silent,
}

/// Builds a scorecard from what the advisor actually emitted and was refused.
///
/// Takes decisions rather than notes so budget censorship is visible: a run
/// where the advisor was cut off after two notes is a different measurement from
/// one where it chose to stop, and a notes-only input cannot tell them apart.
pub fn score_run(outcome: RunOutcome, decisions: &[AdvisorDecision]) -> AdvisorScorecard {
    let mut card = AdvisorScorecard {
        outcome,
        concerns: 0,
        blockers: 0,
        drifts: 0,
        budget_suppressed: 0,
    };
    for decision in decisions {
        match decision {
            AdvisorDecision::Emit(note) => match note.kind() {
                AdvisoryKind::Concern => card.concerns = card.concerns.saturating_add(1),
                AdvisoryKind::Blocker => card.blockers = card.blockers.saturating_add(1),
                AdvisoryKind::Drift => card.drifts = card.drifts.saturating_add(1),
            },
            AdvisorDecision::Suppress(SuppressReason::BudgetExhausted) => {
                card.budget_suppressed = card.budget_suppressed.saturating_add(1)
            }
            // Disabled, OutOfScope, AlreadyRaised and Rejected are not
            // censorship of the advisor's judgement: the first two mean it was
            // never in play, and the last two mean it had nothing new or nothing
            // usable to say. Counting them as suppressed would make a
            // well-behaved advisor look throttled.
            AdvisorDecision::Suppress(_) => {}
        }
    }
    card
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope() -> AdvisorScope {
        AdvisorScope::new(Uuid::from_u128(1), Uuid::from_u128(2))
    }

    fn context<'a>(
        raised: &'a [String],
        enabled: bool,
        budget: AdvisorBudget,
    ) -> AdvisorContext<'a> {
        AdvisorContext {
            scope: scope(),
            enabled,
            budget,
            raised,
        }
    }

    fn proposal<'a>(body: &'a str, key: &'a str) -> AdvisoryProposal<'a> {
        AdvisoryProposal {
            kind: AdvisoryKind::Concern,
            body,
            concern_key: key,
        }
    }

    #[test]
    fn a_scoped_enabled_advisor_with_budget_emits() {
        let raised = Vec::new();
        let context = context(&raised, true, AdvisorBudget::default());
        let decision = decide(
            &context,
            scope().company_id,
            scope().run_id,
            proposal("the run has retried the same tool four times", "tool-loop"),
        );
        let note = decision.emitted().expect("must emit");
        assert_eq!(note.kind(), AdvisoryKind::Concern);
        assert_eq!(note.concern_key(), "tool-loop");
        // The note is bound to the advisor's own run, not to anything the
        // proposal said.
        assert_eq!(note.scope(), scope());
    }

    #[test]
    fn an_event_from_another_run_or_company_is_out_of_scope() {
        let raised = Vec::new();
        let context = context(&raised, true, AdvisorBudget::default());
        for (company, run) in [
            (Uuid::from_u128(99), scope().run_id),
            (scope().company_id, Uuid::from_u128(99)),
        ] {
            assert_eq!(
                decide(&context, company, run, proposal("something", "k")),
                AdvisorDecision::Suppress(SuppressReason::OutOfScope),
            );
        }
    }

    #[test]
    fn budget_exhaustion_is_terminal_for_the_run() {
        let raised = Vec::new();
        let mut budget = AdvisorBudget::new(2);
        assert_eq!(budget.remaining(), 2);
        budget.spend();
        budget.spend();
        assert!(budget.is_exhausted());
        // Spending past zero must not wrap back into having budget.
        budget.spend();
        assert!(budget.is_exhausted());
        assert_eq!(budget.remaining(), 0);

        let context = context(&raised, true, budget);
        assert_eq!(
            decide(
                &context,
                scope().company_id,
                scope().run_id,
                proposal("still worried", "k")
            ),
            AdvisorDecision::Suppress(SuppressReason::BudgetExhausted),
        );
    }

    #[test]
    fn an_allowance_above_the_ceiling_is_clamped_not_honoured() {
        assert_eq!(
            AdvisorBudget::new(u32::MAX).remaining(),
            MAX_NOTES_PER_RUN,
            "a budget that is not bounded is not a budget"
        );
    }

    #[test]
    fn the_operator_switch_outranks_everything_including_a_bad_note() {
        let raised = Vec::new();
        let context = context(&raised, false, AdvisorBudget::default());
        // An empty body would be Rejected if the advisor were enabled; a
        // disabled advisor must not have its output inspected at all.
        assert_eq!(
            decide(
                &context,
                scope().company_id,
                scope().run_id,
                proposal("   ", "k")
            ),
            AdvisorDecision::Suppress(SuppressReason::Disabled),
        );
    }

    #[test]
    fn a_concern_already_raised_is_not_restated() {
        let raised = vec!["tool-loop".to_string()];
        let context = context(&raised, true, AdvisorBudget::default());
        assert_eq!(
            decide(
                &context,
                scope().company_id,
                scope().run_id,
                proposal("the run has retried the same tool again", "tool-loop")
            ),
            AdvisorDecision::Suppress(SuppressReason::AlreadyRaised),
        );
        // A different concern on the same run still gets through.
        assert!(decide(
            &context,
            scope().company_id,
            scope().run_id,
            proposal("it is also editing files outside the task", "scope-drift")
        )
        .emitted()
        .is_some());
    }

    #[test]
    fn an_oversized_body_is_rejected_rather_than_truncated() {
        let raised = Vec::new();
        let context = context(&raised, true, AdvisorBudget::default());
        let body = "x".repeat(ADVISORY_BODY_MAX_BYTES + 1);
        // Truncating would store a note whose meaning the advisor did not
        // choose; refusing keeps the channel honest.
        assert_eq!(
            decide(
                &context,
                scope().company_id,
                scope().run_id,
                proposal(&body, "k")
            ),
            AdvisorDecision::Suppress(SuppressReason::Rejected(AdvisoryRejection::BodyTooLong {
                bytes: ADVISORY_BODY_MAX_BYTES + 1,
                limit: ADVISORY_BODY_MAX_BYTES,
            })),
        );
        // Exactly at the limit is admissible.
        let exact = "y".repeat(ADVISORY_BODY_MAX_BYTES);
        assert!(decide(
            &context,
            scope().company_id,
            scope().run_id,
            proposal(&exact, "k")
        )
        .emitted()
        .is_some());
    }

    #[test]
    fn whitespace_only_advice_does_not_spend_budget() {
        let raised = Vec::new();
        let context = context(&raised, true, AdvisorBudget::default());
        assert_eq!(
            decide(
                &context,
                scope().company_id,
                scope().run_id,
                proposal("  \n\t ", "k")
            ),
            AdvisorDecision::Suppress(SuppressReason::Rejected(AdvisoryRejection::EmptyBody)),
        );
    }

    #[test]
    fn a_note_carries_no_action_field_by_construction() {
        // This is the structural half of "advice is prose, never control": the
        // serialized note has exactly these keys and no action/target/command.
        let note = AdvisoryNote::new(
            scope(),
            AdvisoryKind::Blocker,
            "the run cannot proceed without credentials",
            "missing-credential",
        )
        .unwrap();
        let value = serde_json::to_value(&note).unwrap();
        let keys: Vec<&str> = value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(keys, vec!["body", "concern_key", "kind", "scope"]);
    }

    fn note(kind: AdvisoryKind, key: &str) -> AdvisorDecision {
        AdvisorDecision::Emit(AdvisoryNote::new(scope(), kind, "body", key).unwrap())
    }

    #[test]
    fn the_scorecard_counts_what_was_said_and_what_the_budget_censored() {
        let decisions = vec![
            note(AdvisoryKind::Concern, "a"),
            note(AdvisoryKind::Blocker, "b"),
            note(AdvisoryKind::Drift, "c"),
            AdvisorDecision::Suppress(SuppressReason::BudgetExhausted),
            AdvisorDecision::Suppress(SuppressReason::BudgetExhausted),
        ];
        let card = score_run(RunOutcome::Failure, &decisions);
        assert_eq!(card.concerns, 1);
        assert_eq!(card.blockers, 1);
        assert_eq!(card.drifts, 1);
        assert_eq!(card.total_notes(), 3);
        assert_eq!(card.budget_suppressed, 2);
        assert!(
            card.is_censored(),
            "a cut-off advisor's counts are a lower bound, and the card must say so"
        );
    }

    #[test]
    fn only_budget_exhaustion_counts_as_censorship() {
        // A well-behaved advisor that had nothing new to say must not look
        // throttled: only the budget actually silences judgement.
        let decisions = vec![
            AdvisorDecision::Suppress(SuppressReason::Disabled),
            AdvisorDecision::Suppress(SuppressReason::OutOfScope),
            AdvisorDecision::Suppress(SuppressReason::AlreadyRaised),
            AdvisorDecision::Suppress(SuppressReason::Rejected(AdvisoryRejection::EmptyBody)),
        ];
        let card = score_run(RunOutcome::Success, &decisions);
        assert_eq!(card.budget_suppressed, 0);
        assert!(!card.is_censored());
        assert_eq!(card.signal(), AdvisorSignal::Silent);
    }

    #[test]
    fn signal_distinguishes_a_blocker_before_failure_from_mere_noise() {
        let blocker = vec![note(AdvisoryKind::Blocker, "b")];
        let concern = vec![note(AdvisoryKind::Concern, "c")];
        assert_eq!(
            score_run(RunOutcome::Failure, &blocker).signal(),
            AdvisorSignal::FlaggedThenFailed
        );
        assert_eq!(
            score_run(RunOutcome::Failure, &concern).signal(),
            AdvisorSignal::SpokeThenFailed
        );
        assert_eq!(
            score_run(RunOutcome::Failure, &[]).signal(),
            AdvisorSignal::SilentThenFailed
        );
        assert_eq!(
            score_run(RunOutcome::Success, &blocker).signal(),
            AdvisorSignal::SpokeWithoutFailure
        );
        assert_eq!(
            score_run(RunOutcome::Success, &[]).signal(),
            AdvisorSignal::Silent
        );
    }

    #[test]
    fn a_cancelled_run_is_not_treated_as_a_failure() {
        // Cancellation is an operator decision, not something the advisor
        // missed. Scoring it as a failure would penalise the role for a human
        // stopping the work.
        assert_eq!(
            score_run(RunOutcome::Cancelled, &[]).signal(),
            AdvisorSignal::Silent
        );
        assert_eq!(
            score_run(RunOutcome::Cancelled, &[note(AdvisoryKind::Blocker, "b")]).signal(),
            AdvisorSignal::SpokeWithoutFailure
        );
    }

    #[test]
    fn scorecards_round_trip_so_a_run_can_be_aggregated_later() {
        let card = score_run(RunOutcome::Failure, &[note(AdvisoryKind::Blocker, "b")]);
        let encoded = serde_json::to_string(&card).unwrap();
        let decoded: AdvisorScorecard = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, card);
        assert_eq!(decoded.signal(), AdvisorSignal::FlaggedThenFailed);
    }

    #[test]
    fn suppression_reasons_round_trip_for_the_eval_hook() {
        // The eval hook scores the role from these, so they must survive
        // serialization distinctly rather than collapsing to "no note".
        for reason in [
            SuppressReason::Disabled,
            SuppressReason::BudgetExhausted,
            SuppressReason::OutOfScope,
            SuppressReason::AlreadyRaised,
            SuppressReason::Rejected(AdvisoryRejection::EmptyBody),
        ] {
            let encoded = serde_json::to_string(&reason).unwrap();
            let decoded: SuppressReason = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, reason, "{encoded}");
        }
    }
}
