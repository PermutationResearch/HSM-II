//! Token-budgeted context manager with gate-controlled compaction.
//!
//! ## Provenance (Apache-2.0 §4)
//!
//! Derived from nanocodex `crates/nanocodex/src/model/context_manager.rs` and
//! `compaction.rs`, pinned at commit
//! `81386c9885c96c91fba235d634e391b198e660f1`
//! (<https://github.com/gakonst/nanocodex>, `MIT OR Apache-2.0`,
//! Copyright (c) 2026 Nanocodex Contributors). Vendored reference source
//! lives at `third_party/nanocodex/`; see its `PROVENANCE.md`.
//!
//! **Modifications from upstream (the Phase 3 merge, adoption plan §2):**
//! - Compaction is not self-authorizing. Upstream installs a compacted
//!   history directly; here [`ContextManager::apply_compaction`] requires an
//!   explicit [`GateDecision`] from a [`CompactionGate`] — Company OS binds
//!   this to the LCM semantic-quality admission gate, so compaction that
//!   would erase constraints or proof is refused and the history is left
//!   untouched. Every applied compaction returns a receipt.
//! - The model's context window is configuration, not a hardcoded model-name
//!   lookup (upstream special-cases `gpt-5.6-sol`).
//! - One call-id namespace (function/custom/tool-search collapse to our
//!   single `ToolCall`/`ToolOutput` pair).
//! - No reasoning-item token accounting — no reasoning items exist in this
//!   transcript model yet.
//!
//! Ported unchanged: tool-output truncation at record time (12k default,
//! image-preserving, `[omitted N text items ...]` receipts), back-to-front
//! over-window tool-output rewriting, retained-user-message truncation
//! (64k default, newest-first), user-turn boundary detection with
//! contextual-message markers, and missing/orphan call-pair prompt repair.

use serde::{Deserialize, Serialize};

use crate::{
    estimate::{
        self, estimate_item_tokens, estimate_items_tokens, message_text_token_count,
        truncate_middle_with_token_budget,
    },
    projection::{self, ProjectionFact, TranscriptProjection},
    transcript::{MessageRole, OutputPart, TranscriptItem},
    ContextError,
};

/// Message rewritten over a trimmed tool output (ported verbatim).
pub const CONTEXT_WINDOW_TRUNCATED_OUTPUT_MESSAGE: &str =
    "Output exceeded the available model context and was truncated";

#[derive(Clone, Debug)]
pub struct ContextConfig {
    /// Model context window, in tokens.
    pub context_window_tokens: u64,
    /// Fraction of the window (percent) at which compaction should trigger.
    pub compact_at_percent: u64,
    /// Per-tool-output token cap applied at record time.
    pub tool_output_token_limit: usize,
    /// Budget for retained user messages when a compaction is installed.
    pub retained_message_token_budget: usize,
    /// Recent user turns a compaction plan must leave untouched.
    pub min_preserved_recent_turns: usize,
    /// `(start, end)` marker pairs identifying contextual (re-injectable)
    /// user messages that are NOT conversation turns.
    pub contextual_markers: Vec<(String, String)>,
}

impl Default for ContextConfig {
    fn default() -> Self {
        Self {
            context_window_tokens: 272_000,
            compact_at_percent: 90,
            tool_output_token_limit: 12_000,
            retained_message_token_budget: 64_000,
            min_preserved_recent_turns: 2,
            contextual_markers: contextual_markers(),
        }
    }
}

impl ContextConfig {
    /// Conservative limits for a constrained embeddable process. Product
    /// runtimes keep [`Default`] for compatibility; the native headless
    /// adapter opts into this profile explicitly.
    #[must_use]
    pub fn minimal() -> Self {
        Self {
            context_window_tokens: 32_000,
            compact_at_percent: 85,
            tool_output_token_limit: 4_096,
            retained_message_token_budget: 8_192,
            min_preserved_recent_turns: 2,
            contextual_markers: contextual_markers(),
        }
    }

    pub fn auto_compact_token_limit(&self) -> u64 {
        self.context_window_tokens
            .saturating_mul(self.compact_at_percent)
            / 100
    }
}

fn contextual_markers() -> Vec<(String, String)> {
    vec![
        (
            "# AGENTS.md instructions".to_owned(),
            "</INSTRUCTIONS>".to_owned(),
        ),
        (
            "<environment_context>".to_owned(),
            "</environment_context>".to_owned(),
        ),
    ]
}

/// Marker inventoried from the window a compaction would summarize. Kinds
/// mirror the monolith's `lcm::semantic_quality::MarkerKind` serde names
/// exactly (duplicated, not imported: crate deps point monolith → crates).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateMarkerKind {
    TaskObjective,
    FileReference,
    Decision,
    Constraint,
    ToolResult,
    GovernanceReceipt,
    HandoffFact,
    Interruption,
    TruncationReceipt,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GateMarker {
    pub kind: GateMarkerKind,
    pub evidence: String,
}

/// What the gate is asked to admit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GateProposal {
    /// The summary text that would replace the summarized window.
    pub summary: String,
    /// How many recent user turns the plan preserves verbatim.
    pub preserved_recent_turns: usize,
    /// Number of items the summary replaces.
    pub summarized_items: usize,
    /// Opaque rollback pointer to the pre-compaction state (journal leaf,
    /// snapshot id, …) minted by the integration layer.
    pub rollback_pointer: String,
}

/// The gate's decision — an admission receipt or a refusal with reason.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GateDecision {
    pub admitted: bool,
    pub refusal_reason: Option<String>,
    /// Opaque receipt payload from the gate (loss report, verdict, …),
    /// carried into the compaction receipt verbatim.
    pub receipt: serde_json::Value,
}

/// Admission gate for compaction. Company OS implements this over the LCM
/// semantic-quality gate; tests implement it directly.
pub trait CompactionGate {
    fn admit(&self, markers: &[GateMarker], proposal: &GateProposal) -> GateDecision;
}

/// A planned (not yet applied) compaction: pure data, no mutation.
#[derive(Clone, Debug, PartialEq)]
pub struct CompactionPlan {
    /// Items the summary would replace (the summarized window).
    pub summarized: Vec<TranscriptItem>,
    /// Contextual user messages to re-inject after the retained window.
    pub canonical_context: Vec<TranscriptItem>,
    /// User messages retained verbatim (already budget-truncated).
    pub retained: Vec<TranscriptItem>,
    /// Recent items after the cut that stay untouched.
    pub recent: Vec<TranscriptItem>,
    pub preserved_recent_turns: usize,
}

/// Receipt for one applied compaction.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CompactionReceipt {
    pub items_before: usize,
    pub items_after: usize,
    pub estimated_tokens_before: u64,
    pub estimated_tokens_after: u64,
    pub preserved_recent_turns: usize,
    pub gate: GateDecision,
}

/// Typed model-visible transcript with token accounting.
pub struct ContextManager {
    config: ContextConfig,
    items: Vec<TranscriptItem>,
    /// Total tokens last reported by the provider, if any.
    reported_total_tokens: Option<u64>,
    /// Trusted metadata used to derive prompt projections. Raw transcript
    /// items remain the immutable evidence source.
    projection_facts: Vec<ProjectionFact>,
}

impl ContextManager {
    pub fn new(config: ContextConfig) -> Self {
        Self {
            config,
            items: Vec::new(),
            reported_total_tokens: None,
            projection_facts: Vec::new(),
        }
    }

    pub fn items(&self) -> &[TranscriptItem] {
        &self.items
    }

    pub fn config(&self) -> &ContextConfig {
        &self.config
    }

    /// Records items, applying the per-tool-output token cap at entry.
    pub fn record_items(&mut self, items: impl IntoIterator<Item = TranscriptItem>) {
        let limit = self.config.tool_output_token_limit;
        for item in items {
            self.items.push(truncate_tool_output(item, limit));
        }
    }

    /// Records one trusted projection fact without rewriting transcript
    /// evidence. Unknown and ambiguous facts fail closed during projection.
    pub fn record_projection_fact(&mut self, fact: ProjectionFact) -> bool {
        if self.items.iter().any(|item| {
            matches!(item, TranscriptItem::ToolCall { call_id, .. } if call_id == fact.call_id())
        }) {
            self.projection_facts.push(fact);
            true
        } else {
            false
        }
    }

    /// Records trusted projection facts without rewriting transcript evidence,
    /// returning the number bound to a call in the current transcript.
    pub fn record_projection_facts(
        &mut self,
        facts: impl IntoIterator<Item = ProjectionFact>,
    ) -> usize {
        let mut recorded = 0;
        for fact in facts {
            recorded += usize::from(self.record_projection_fact(fact));
        }
        recorded
    }

    /// Updates the provider-reported token total after a model call.
    pub fn update_reported_tokens(&mut self, total_tokens: Option<u64>) {
        if let Some(total) = total_tokens {
            self.reported_total_tokens = Some(total);
        }
    }

    /// Active context estimate: provider-reported total plus the estimated
    /// local tail recorded after the last model-generated item.
    pub fn active_context_tokens(&self) -> u64 {
        let reported = self.reported_total_tokens.unwrap_or(0);
        let tail_start = self
            .items
            .iter()
            .rposition(estimate::is_model_generated)
            .map_or(0, |index| index + 1);
        let local_tail = estimate_items_tokens(&self.items[tail_start..]);
        if self.reported_total_tokens.is_none() {
            // Nothing reported yet: estimate everything.
            estimate_items_tokens(&self.items)
        } else {
            reported.saturating_add(local_tail)
        }
    }

    pub fn should_compact(&self) -> bool {
        self.active_context_tokens() >= self.config.auto_compact_token_limit()
    }

    /// Rewrites trailing tool outputs (newest first) with an explicit
    /// truncation message until the estimate fits the window. Returns how
    /// many outputs were rewritten. Lossy but receipted: every rewrite
    /// leaves [`CONTEXT_WINDOW_TRUNCATED_OUTPUT_MESSAGE`] in place.
    pub fn trim_tool_outputs_to_fit_window(&mut self) -> usize {
        let window = self.config.context_window_tokens;
        let mut estimated = self.active_context_tokens();
        let mut rewritten = 0usize;
        for item in self.items.iter_mut().rev() {
            if estimated <= window {
                break;
            }
            // Match upstream's trailing-output rule: once a non-tool item is
            // reached, older outputs belong to an earlier turn and must not be
            // rewritten to make the current tail fit.
            if !matches!(item, TranscriptItem::ToolOutput { .. }) {
                break;
            }
            let before = estimate_item_tokens(item);
            if let TranscriptItem::ToolOutput { parts, .. } = item {
                *parts = vec![OutputPart::Text {
                    text: CONTEXT_WINDOW_TRUNCATED_OUTPUT_MESSAGE.to_owned(),
                }];
            }
            let after = estimate_item_tokens(item);
            estimated = estimated.saturating_sub(before.saturating_sub(after));
            rewritten += 1;
        }
        rewritten
    }

    /// Prompt-ready projection plus an auditable receipt for every omitted
    /// completed call/output pair. Raw history is never mutated.
    pub fn prompt_projection(&self) -> TranscriptProjection {
        projection::project(&self.items, &self.projection_facts)
    }

    /// Compatibility view for callers that only need prompt-ready items.
    pub fn prompt_items(&self) -> Vec<TranscriptItem> {
        self.prompt_projection().items
    }

    /// True when this user message is contextual (instructions/environment)
    /// rather than a conversation turn.
    pub fn is_contextual_user_message(&self, item: &TranscriptItem) -> bool {
        let TranscriptItem::Message {
            role: MessageRole::User,
            content,
            ..
        } = item
        else {
            return false;
        };
        self.config
            .contextual_markers
            .iter()
            .any(|(start, end)| matches_marked_text(start, end, content))
    }

    fn is_user_turn_boundary(&self, item: &TranscriptItem) -> bool {
        item.is_user_message() && !self.is_contextual_user_message(item)
    }

    /// Plans a compaction that preserves the configured recent turns.
    /// Returns `None` when there are not enough turns to both summarize
    /// something and preserve the minimum — never a degenerate plan.
    pub fn plan_compaction(&self) -> Option<CompactionPlan> {
        let boundaries: Vec<usize> = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| self.is_user_turn_boundary(item))
            .map(|(index, _)| index)
            .collect();
        let preserved = self.config.min_preserved_recent_turns;
        if boundaries.len() <= preserved {
            return None;
        }
        // Cut at the boundary that leaves exactly `preserved` recent turns.
        let cut = boundaries[boundaries.len() - preserved];
        if cut == 0 {
            return None;
        }
        let (window, recent) = self.items.split_at(cut);
        let canonical_context: Vec<TranscriptItem> = window
            .iter()
            .filter(|item| self.is_contextual_user_message(item))
            .cloned()
            .collect();
        let retained_raw: Vec<TranscriptItem> = window
            .iter()
            .filter(|item| self.is_user_turn_boundary(item))
            .cloned()
            .collect();
        let retained =
            truncate_retained_messages(retained_raw, self.config.retained_message_token_budget);
        Some(CompactionPlan {
            summarized: window.to_vec(),
            canonical_context,
            retained,
            recent: recent.to_vec(),
            preserved_recent_turns: preserved,
        })
    }

    /// Applies a gate-admitted compaction, replacing the summarized window
    /// with retained messages + canonical context + the summary item.
    ///
    /// # Errors
    ///
    /// [`ContextError::CompactionRefused`] when the decision is not admitted
    /// — the history is left completely untouched (fail closed).
    pub fn apply_compaction(
        &mut self,
        plan: &CompactionPlan,
        summary: &str,
        decision: GateDecision,
    ) -> Result<CompactionReceipt, ContextError> {
        if !decision.admitted {
            return Err(ContextError::CompactionRefused {
                reason: decision
                    .refusal_reason
                    .unwrap_or_else(|| "gate refused without a reason".to_owned()),
            });
        }
        let before_items = self.items.len();
        let before_tokens = estimate_items_tokens(&self.items);
        let mut installed = Vec::with_capacity(
            plan.retained.len() + plan.canonical_context.len() + plan.recent.len() + 1,
        );
        installed.extend(plan.retained.iter().cloned());
        installed.extend(plan.canonical_context.iter().cloned());
        installed.push(TranscriptItem::Compaction {
            summary: summary.to_owned(),
        });
        installed.extend(plan.recent.iter().cloned());
        self.items = installed;
        let retained_call_ids: std::collections::HashSet<&str> = self
            .items
            .iter()
            .filter_map(|item| match item {
                TranscriptItem::ToolCall { call_id, .. } => Some(call_id.as_str()),
                _ => None,
            })
            .collect();
        self.projection_facts
            .retain(|fact| retained_call_ids.contains(fact.call_id()));
        // Reported totals describe the pre-compaction transcript; estimates
        // take over until the next provider report.
        self.reported_total_tokens = None;
        Ok(CompactionReceipt {
            items_before: before_items,
            items_after: self.items.len(),
            estimated_tokens_before: before_tokens,
            estimated_tokens_after: estimate_items_tokens(&self.items),
            preserved_recent_turns: plan.preserved_recent_turns,
            gate: decision,
        })
    }
}

fn matches_marked_text(start: &str, end: &str, text: &str) -> bool {
    let text = text.trim();
    text.get(..start.len())
        .is_some_and(|candidate| candidate.eq_ignore_ascii_case(start))
        && text
            .get(text.len().saturating_sub(end.len())..)
            .is_some_and(|candidate| candidate.eq_ignore_ascii_case(end))
}

/// Keeps the newest messages within `max_tokens`, truncating the straddling
/// message and dropping older ones (ported newest-first semantics).
fn truncate_retained_messages(
    items: Vec<TranscriptItem>,
    max_tokens: usize,
) -> Vec<TranscriptItem> {
    let mut remaining = max_tokens;
    let mut retained = Vec::with_capacity(items.len());
    for mut item in items.into_iter().rev() {
        if remaining == 0 {
            continue;
        }
        let tokens = message_text_token_count(&item).max(1);
        if tokens <= remaining {
            retained.push(item);
            remaining -= tokens;
        } else {
            if let TranscriptItem::Message { content, .. } = &mut item {
                *content = truncate_middle_with_token_budget(content, remaining);
                if !content.is_empty() {
                    retained.push(item);
                }
            }
            remaining = 0;
        }
    }
    retained.reverse();
    retained
}

/// Applies the per-output token cap: text parts truncate (middle, receipted),
/// images and encrypted parts pass through, fully-omitted text parts leave an
/// `[omitted N text items ...]` receipt.
fn truncate_tool_output(item: TranscriptItem, token_limit: usize) -> TranscriptItem {
    let TranscriptItem::ToolOutput { call_id, parts } = item else {
        return item;
    };
    let mut remaining = token_limit;
    let mut omitted = 0usize;
    let mut output = Vec::with_capacity(parts.len());
    for mut part in parts {
        match &mut part {
            OutputPart::Text { text } => {
                if remaining == 0 {
                    omitted += 1;
                    continue;
                }
                let tokens = text.len().div_ceil(estimate::APPROX_BYTES_PER_TOKEN);
                if tokens <= remaining {
                    remaining -= tokens;
                    output.push(part);
                } else {
                    *text = truncate_middle_with_token_budget(text, remaining);
                    if text.is_empty() {
                        omitted += 1;
                    } else {
                        output.push(part);
                    }
                    remaining = 0;
                }
            }
            OutputPart::Image { .. } | OutputPart::Encrypted { .. } => output.push(part),
        }
    }
    if omitted > 0 {
        output.push(OutputPart::Text {
            text: format!("[omitted {omitted} text items ...]"),
        });
    }
    TranscriptItem::ToolOutput {
        call_id,
        parts: output,
    }
}
