//! # hsm-agent-context
//!
//! Token-budgeted context management for the embeddable agent stack — the
//! adoption plan's Phase 3: nanocodex's budgeting mechanics merged UNDER the
//! Company OS LCM admission gate.
//!
//! Two classes of context reduction, with different authority requirements:
//!
//! 1. **Receipted truncation** (this crate decides): per-tool-output caps at
//!    record time, over-window tool-output rewriting, retained-message
//!    budgets. Always lossy-but-visible — every truncation leaves an explicit
//!    receipt (`…N tokens truncated…`, `[omitted N text items ...]`,
//!    [`manager::CONTEXT_WINDOW_TRUNCATED_OUTPUT_MESSAGE`]) in the transcript,
//!    which the LCM marker inventory can see and score.
//! 2. **Compaction** (the gate decides): replacing a window of history with a
//!    summary is destructive and self-serving if unchecked. Here it is
//!    plan → gate → apply: [`ContextManager::plan_compaction`] produces pure
//!    data, a [`CompactionGate`] (Company OS: the LCM semantic-quality gate)
//!    admits or refuses, and [`ContextManager::apply_compaction`] refuses to
//!    mutate without an admitted decision. Every applied compaction returns
//!    a [`CompactionReceipt`].
//!
//! No I/O, no Postgres, no LLM calls: summarization text is produced by the
//! caller (the executor's model loop), and the gate binding lives in the
//! monolith (`src/lcm/`).

mod deferred;
mod estimate;
mod manager;
mod projection;
mod transcript;

pub use deferred::{
    text_trajectory_misses, DeferredCompactor, DeferredConfig, DeferredOutcome, SummaryProvider,
    ValidationMode, ValidationReport,
};
pub use estimate::{
    estimate_item_tokens, estimate_items_tokens, truncate_middle_with_token_budget,
};
pub use manager::{
    CompactionGate, CompactionPlan, CompactionReceipt, ContextConfig, ContextManager, GateDecision,
    GateMarker, GateMarkerKind, GateProposal, CONTEXT_WINDOW_TRUNCATED_OUTPUT_MESSAGE,
};
pub use projection::{
    ConsumerReferences, ProjectionDecision, ProjectionFact, TranscriptProjection,
};
pub use transcript::{MessageRole, OutputPart, ReasoningItem, TranscriptItem};

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ContextError {
    /// The admission gate refused the compaction; history is untouched.
    #[error("compaction refused by admission gate: {reason}")]
    CompactionRefused { reason: String },
}
