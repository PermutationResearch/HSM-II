//! Deterministic routing policy for Company OS memory retrieval.
//!
//! The controller is deliberately pure: it decides which retrieval channels
//! are admissible, but performs no I/O.  This keeps routing independently
//! testable and makes every expensive/noisy channel an explicit policy choice.

use serde::{Deserialize, Serialize};

use super::memory_retrieval::RetrievalSurface;

/// v2 (2026-09-06): the temporal and recency channels vote only behind an
/// explicit bitemporal filter. A temporal phrase alone keeps the `Temporal`
/// intent for telemetry but ranks on content only. See `channel_decisions`.
pub const ADAPTIVE_RETRIEVAL_POLICY_VERSION: &str = "adaptive-retrieval-v2";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetrievalIntent {
    ExactFactual,
    Semantic,
    Temporal,
    Relational,
    GlobalSynthesis,
    Research,
}

impl RetrievalIntent {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ExactFactual => "exact_factual",
            Self::Semantic => "semantic",
            Self::Temporal => "temporal",
            Self::Relational => "relational",
            Self::GlobalSynthesis => "global_synthesis",
            Self::Research => "research",
        }
    }

    /// Parse a caller override. `auto` means that the deterministic classifier
    /// remains authoritative and therefore returns `None`.
    pub fn parse_override(raw: Option<&str>) -> Result<Option<Self>, &'static str> {
        let Some(raw) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
            return Ok(None);
        };
        match raw.to_ascii_lowercase().replace('-', "_").as_str() {
            "auto" => Ok(None),
            "exact" | "factual" | "exact_factual" | "fast" => Ok(Some(Self::ExactFactual)),
            "semantic" | "hybrid" | "deep" => Ok(Some(Self::Semantic)),
            "temporal" | "time" | "recency" => Ok(Some(Self::Temporal)),
            "relational" | "relation" | "graph" | "ppr" => Ok(Some(Self::Relational)),
            "global" | "global_synthesis" | "community" => Ok(Some(Self::GlobalSynthesis)),
            "research" | "research_dag" => Ok(Some(Self::Research)),
            _ => Err(
                "intent must be one of: auto, exact_factual, semantic, temporal, relational, global_synthesis, research",
            ),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LexicalMode {
    Plain,
    WebsearchOr,
    ExactPhrase,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetrievalChannel {
    Lexical,
    Dense,
    Rerank,
    Temporal,
    Recency,
    GraphPpr,
    CommunitySummaries,
    ResearchDag,
    CitationVerifier,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelDecision {
    pub channel: RetrievalChannel,
    pub enabled: bool,
    pub reason_code: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetrievalBudgets {
    pub output_limit: usize,
    pub lexical_candidates: usize,
    pub dense_candidates: usize,
    pub rerank_candidates: usize,
    pub temporal_candidates: usize,
    pub graph_seeds: usize,
    pub graph_iterations: usize,
    pub community_summaries: usize,
    pub research_workers: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClassifierEvidence {
    pub matched_signals: Vec<String>,
    pub explicit_override: bool,
    pub temporal_filter_present: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdaptiveRetrievalPlan {
    pub policy_version: String,
    pub primary_intent: RetrievalIntent,
    pub lexical_mode: LexicalMode,
    pub retrieval_surface: RetrievalSurface,
    pub channels: Vec<ChannelDecision>,
    pub budgets: RetrievalBudgets,
    pub classifier: ClassifierEvidence,
}

impl AdaptiveRetrievalPlan {
    pub fn channel_enabled(&self, channel: RetrievalChannel) -> bool {
        self.channels
            .iter()
            .any(|decision| decision.channel == channel && decision.enabled)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct AdaptiveRetrievalRequest<'a> {
    pub query: &'a str,
    pub intent_override: Option<RetrievalIntent>,
    pub has_temporal_filters: bool,
    pub output_limit: usize,
}

pub fn build_adaptive_retrieval_plan(
    request: AdaptiveRetrievalRequest<'_>,
) -> AdaptiveRetrievalPlan {
    let (intent, signals) = match request.intent_override {
        Some(intent) => (
            intent,
            vec![format!("explicit_override:{}", intent.as_str())],
        ),
        None => classify_intent(request.query, request.has_temporal_filters),
    };
    // Policy v2: without an anchor date the recency channel is `updated_at
    // DESC` and the temporal channel anchors at now(), so both rank by
    // ingestion order and carry no information about the question. Letting
    // them vote on phrase-only temporal queries measured recall@10 0.6009 for
    // the auto route versus 0.7517 for the content-only semantic route on the
    // pooled LongMemEval gate (2026-08-04 artifact). The temporal literature
    // ranks atemporal profiles on content alone and blends time only with a
    // real anchor (Jones & Diaz 2007; LongMemEval's time-aware expansion helps
    // only with a strong range extractor), so the phrase keeps the intent for
    // telemetry and the channels stay off until a caller supplies a filter.
    let explicit_temporal_filter = request.has_temporal_filters;
    // Keyed on the resolved intent rather than the `temporal:` signal prefix:
    // an explicit `intent_override` of `Temporal` never emits that prefix (its
    // signal is `explicit_override:temporal`), but it still means the intent
    // is Temporal with no filter, so it must take the same content-only route
    // as a classifier-detected temporal phrase.
    let temporal_phrase_only = !explicit_temporal_filter && intent == RetrievalIntent::Temporal;
    let lexical_mode = lexical_mode_for(request.query, intent);
    let retrieval_surface = match intent {
        RetrievalIntent::GlobalSynthesis => RetrievalSurface::L0L1,
        _ => RetrievalSurface::Full,
    };
    let output_limit = request.output_limit.clamp(1, 100);
    let budgets = budgets_for(intent, output_limit, explicit_temporal_filter);
    let channels = channel_decisions(intent, explicit_temporal_filter, temporal_phrase_only);

    AdaptiveRetrievalPlan {
        policy_version: ADAPTIVE_RETRIEVAL_POLICY_VERSION.to_string(),
        primary_intent: intent,
        lexical_mode,
        retrieval_surface,
        channels,
        budgets,
        classifier: ClassifierEvidence {
            matched_signals: signals,
            explicit_override: request.intent_override.is_some(),
            temporal_filter_present: request.has_temporal_filters,
        },
    }
}

fn classify_intent(query: &str, has_temporal_filters: bool) -> (RetrievalIntent, Vec<String>) {
    if has_temporal_filters {
        return (
            RetrievalIntent::Temporal,
            vec!["temporal:explicit_filter".to_string()],
        );
    }

    let trimmed = query.trim();
    let lower = trimmed.to_ascii_lowercase();
    let word_count = trimmed.split_whitespace().count();

    if let Some(signal) = first_signal(
        &lower,
        &[
            "research ",
            "investigate ",
            "deep dive",
            "with citations",
            "cite sources",
            "verify the sources",
        ],
    ) {
        return (
            RetrievalIntent::Research,
            vec![format!("research:{signal}")],
        );
    }
    if let Some(signal) = first_signal(
        &lower,
        &[
            "across the company",
            "across all",
            "company-wide",
            "overall themes",
            "key themes",
            "summarize everything",
            "global summary",
        ],
    ) {
        return (
            RetrievalIntent::GlobalSynthesis,
            vec![format!("global:{signal}")],
        );
    }
    if let Some(signal) = first_signal(
        &lower,
        &[
            "depends on",
            "dependency of",
            "related to",
            "connected to",
            "relationship between",
            "root cause",
            "downstream impact",
            "upstream impact",
            "multi-hop",
        ],
    ) {
        return (
            RetrievalIntent::Relational,
            vec![format!("relational:{signal}")],
        );
    }
    if let Some(signal) = first_signal(
        &lower,
        &[
            "latest",
            "most recent",
            "recently",
            "as of ",
            "since ",
            "before ",
            "after ",
            "last week",
            "last month",
            "last quarter",
            "last year",
            "when did",
            "what changed",
            "timeline",
        ],
    ) {
        return (
            RetrievalIntent::Temporal,
            vec![format!("temporal:{signal}")],
        );
    }
    if let Some(signal) = first_word_signal(&lower, &["first", "earlier", "later"]) {
        return (
            RetrievalIntent::Temporal,
            vec![format!("temporal:{signal}")],
        );
    }
    if let Some(signal) = first_signal(
        &lower,
        &[
            "in january",
            "in february",
            "in march",
            "in april",
            "in may",
            "in june",
            "in july",
            "in august",
            "in september",
            "in october",
            "in november",
            "in december",
        ],
    ) {
        return (
            RetrievalIntent::Temporal,
            vec![format!("temporal:{signal}")],
        );
    }

    if is_fully_quoted_phrase(trimmed) {
        return (
            RetrievalIntent::ExactFactual,
            vec!["exact:quoted_phrase".to_string()],
        );
    }
    if let Some(token) = trimmed
        .split_whitespace()
        .find(|token| looks_like_identifier(token))
    {
        return (
            RetrievalIntent::ExactFactual,
            vec![format!("exact:identifier:{token}")],
        );
    }
    let factual_prefix = [
        "who is ",
        "who owns ",
        "what is ",
        "what are ",
        "where is ",
        "how many ",
        "which ",
    ]
    .iter()
    .find(|prefix| lower.starts_with(**prefix));
    if let Some(prefix) = factual_prefix {
        return (
            RetrievalIntent::ExactFactual,
            vec![format!("exact:factual_prefix:{}", prefix.trim())],
        );
    }
    if word_count <= 5 && !trimmed.is_empty() {
        return (
            RetrievalIntent::ExactFactual,
            vec!["exact:short_lookup".to_string()],
        );
    }

    (
        RetrievalIntent::Semantic,
        vec!["semantic:fallback".to_string()],
    )
}

fn first_signal<'a>(haystack: &str, signals: &'a [&str]) -> Option<&'a str> {
    signals
        .iter()
        .copied()
        .find(|signal| haystack.contains(signal))
}

fn first_word_signal<'a>(haystack: &str, signals: &'a [&str]) -> Option<&'a str> {
    haystack
        .split(|character: char| !character.is_ascii_alphanumeric())
        .find_map(|word| signals.iter().copied().find(|signal| word == *signal))
}

fn is_fully_quoted_phrase(query: &str) -> bool {
    let mut characters = query.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    if !matches!(first, '"' | '\'') {
        return false;
    }
    let Some(last) = characters.next_back() else {
        return false;
    };
    // A single quoted phrase must not contain the same quote character again
    // in its interior: `"refund" or "chargeback"` starts and ends with `"`
    // but is two phrases joined by `or`, not one fully quoted phrase.
    last == first && !characters.as_str().contains(first)
}

fn looks_like_identifier(token: &str) -> bool {
    let cleaned = token.trim_matches(|c: char| matches!(c, ',' | ';' | '(' | ')' | '[' | ']'));
    cleaned.len() >= 4
        && cleaned.chars().any(|c| c.is_ascii_digit())
        && cleaned
            .chars()
            .any(|c| matches!(c, '-' | '_' | '/' | ':' | '.' | '@'))
}

fn lexical_mode_for(query: &str, intent: RetrievalIntent) -> LexicalMode {
    if is_fully_quoted_phrase(query.trim()) {
        LexicalMode::ExactPhrase
    } else if matches!(
        intent,
        RetrievalIntent::ExactFactual
            | RetrievalIntent::Semantic
            | RetrievalIntent::Temporal
            | RetrievalIntent::Relational
            | RetrievalIntent::Research
    ) {
        LexicalMode::WebsearchOr
    } else {
        LexicalMode::Plain
    }
}

fn budgets_for(
    intent: RetrievalIntent,
    output_limit: usize,
    temporal_enabled: bool,
) -> RetrievalBudgets {
    let base = output_limit.saturating_mul(8).clamp(24, 200);
    RetrievalBudgets {
        output_limit,
        lexical_candidates: base,
        dense_candidates: if intent == RetrievalIntent::ExactFactual {
            0
        } else {
            base
        },
        rerank_candidates: if matches!(
            intent,
            RetrievalIntent::Semantic | RetrievalIntent::Relational | RetrievalIntent::Research
        ) {
            base.min(40)
        } else {
            0
        },
        temporal_candidates: if temporal_enabled { base } else { 0 },
        graph_seeds: if matches!(
            intent,
            RetrievalIntent::Relational | RetrievalIntent::Research
        ) {
            12
        } else {
            0
        },
        graph_iterations: if matches!(
            intent,
            RetrievalIntent::Relational | RetrievalIntent::Research
        ) {
            32
        } else {
            0
        },
        community_summaries: if matches!(
            intent,
            RetrievalIntent::GlobalSynthesis | RetrievalIntent::Research
        ) && !temporal_enabled
        {
            output_limit.min(12)
        } else {
            0
        },
        research_workers: if intent == RetrievalIntent::Research {
            4
        } else {
            0
        },
    }
}

fn channel_decisions(
    intent: RetrievalIntent,
    explicit_temporal_filter: bool,
    temporal_phrase_only: bool,
) -> Vec<ChannelDecision> {
    let enabled = |channel, reason: &str| ChannelDecision {
        channel,
        enabled: true,
        reason_code: reason.to_string(),
    };
    let skipped = |channel, reason: &str| ChannelDecision {
        channel,
        enabled: false,
        reason_code: reason.to_string(),
    };

    let semantic = intent != RetrievalIntent::ExactFactual;
    let rerank = matches!(
        intent,
        RetrievalIntent::Semantic | RetrievalIntent::Relational | RetrievalIntent::Research
    );
    let graph = matches!(
        intent,
        RetrievalIntent::Relational | RetrievalIntent::Research
    );
    let community_intent = matches!(
        intent,
        RetrievalIntent::GlobalSynthesis | RetrievalIntent::Research
    );
    // Community summaries aggregate member text without bitemporal predicates,
    // so admitting them under a validity/date filter would fuse results the
    // filter is supposed to exclude. Suppress the channel and say why.
    let communities = community_intent && !explicit_temporal_filter;
    let research = intent == RetrievalIntent::Research;

    vec![
        enabled(RetrievalChannel::Lexical, "baseline_for_every_route"),
        if semantic {
            enabled(RetrievalChannel::Dense, "semantic_route")
        } else {
            skipped(RetrievalChannel::Dense, "exact_route_forbids_embeddings")
        },
        if rerank {
            enabled(RetrievalChannel::Rerank, "bounded_semantic_slate")
        } else {
            skipped(RetrievalChannel::Rerank, "route_does_not_need_reranking")
        },
        if explicit_temporal_filter {
            // Under v2 an explicit bitemporal filter is the only thing that
            // enables this channel; Temporal intent alone never does (see
            // `temporal_phrase_only` above), so the reason names the actual
            // gate rather than implying intent is sufficient.
            enabled(RetrievalChannel::Temporal, "explicit_temporal_filter")
        } else if temporal_phrase_only {
            skipped(
                RetrievalChannel::Temporal,
                "temporal_phrase_without_filter_ranks_on_content",
            )
        } else {
            skipped(RetrievalChannel::Temporal, "no_temporal_intent_or_filter")
        },
        if explicit_temporal_filter {
            enabled(RetrievalChannel::Recency, "explicit_temporal_filter")
        } else if temporal_phrase_only {
            skipped(
                RetrievalChannel::Recency,
                "temporal_phrase_without_filter_ranks_on_content",
            )
        } else {
            skipped(RetrievalChannel::Recency, "no_temporal_intent_or_filter")
        },
        if graph {
            enabled(RetrievalChannel::GraphPpr, "relational_or_research_route")
        } else {
            skipped(RetrievalChannel::GraphPpr, "no_relational_intent")
        },
        if communities {
            enabled(
                RetrievalChannel::CommunitySummaries,
                "global_or_research_route",
            )
        } else if community_intent {
            skipped(
                RetrievalChannel::CommunitySummaries,
                "bitemporal_filters_bypass_community_summaries",
            )
        } else {
            skipped(
                RetrievalChannel::CommunitySummaries,
                "no_global_synthesis_intent",
            )
        },
        if research {
            enabled(RetrievalChannel::ResearchDag, "explicit_research_route")
        } else {
            skipped(RetrievalChannel::ResearchDag, "not_a_research_route")
        },
        if research {
            enabled(
                RetrievalChannel::CitationVerifier,
                "research_requires_independent_verification",
            )
        } else {
            skipped(RetrievalChannel::CitationVerifier, "not_a_research_route")
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(query: &str) -> AdaptiveRetrievalPlan {
        build_adaptive_retrieval_plan(AdaptiveRetrievalRequest {
            query,
            intent_override: None,
            has_temporal_filters: false,
            output_limit: 10,
        })
    }

    fn skipped_reason(plan: &AdaptiveRetrievalPlan, channel: RetrievalChannel) -> Option<&str> {
        plan.channels
            .iter()
            .find(|decision| decision.channel == channel && !decision.enabled)
            .map(|decision| decision.reason_code.as_str())
    }

    #[test]
    fn exact_identifier_is_lexical_only_and_uses_full_surface() {
        let plan = plan("incident INC-1042");
        assert_eq!(plan.primary_intent, RetrievalIntent::ExactFactual);
        assert_eq!(plan.retrieval_surface, RetrievalSurface::Full);
        assert!(plan.channel_enabled(RetrievalChannel::Lexical));
        assert!(!plan.channel_enabled(RetrievalChannel::Dense));
        assert!(!plan.channel_enabled(RetrievalChannel::Rerank));
        assert!(!plan.channel_enabled(RetrievalChannel::Temporal));
        assert!(!plan.channel_enabled(RetrievalChannel::Recency));
        assert!(!plan.channel_enabled(RetrievalChannel::GraphPpr));
    }

    #[test]
    fn non_temporal_semantic_query_does_not_admit_time_channels() {
        let plan = plan("Explain how our refund policy handles unusual customer circumstances");
        assert_eq!(plan.primary_intent, RetrievalIntent::Semantic);
        assert!(plan.channel_enabled(RetrievalChannel::Dense));
        assert!(plan.channel_enabled(RetrievalChannel::Rerank));
        assert!(!plan.channel_enabled(RetrievalChannel::Temporal));
        assert!(!plan.channel_enabled(RetrievalChannel::Recency));
    }

    #[test]
    fn explicit_date_filter_forces_temporal_route() {
        let plan = build_adaptive_retrieval_plan(AdaptiveRetrievalRequest {
            query: "refund policy",
            intent_override: None,
            has_temporal_filters: true,
            output_limit: 10,
        });
        assert_eq!(plan.primary_intent, RetrievalIntent::Temporal);
        assert!(plan.channel_enabled(RetrievalChannel::Temporal));
        assert!(plan.channel_enabled(RetrievalChannel::Recency));
    }

    #[test]
    fn comparative_order_question_with_embedded_quotes_uses_temporal_route() {
        let plan = plan(
            "Which event did I attend first, the 'Effective Time Management' workshop or the 'Data Analysis using Python' webinar?",
        );
        assert_eq!(plan.primary_intent, RetrievalIntent::Temporal);
        assert_eq!(plan.lexical_mode, LexicalMode::WebsearchOr);
        assert!(plan.channel_enabled(RetrievalChannel::Dense));
        // Policy v2: a temporal phrase without an explicit filter ranks on
        // content only; the time channels would rank by ingestion order.
        assert!(!plan.channel_enabled(RetrievalChannel::Temporal));
        assert!(!plan.channel_enabled(RetrievalChannel::Recency));
        assert_eq!(plan.budgets.temporal_candidates, 0);
        assert_eq!(
            skipped_reason(&plan, RetrievalChannel::Temporal),
            Some("temporal_phrase_without_filter_ranks_on_content")
        );
        assert_eq!(
            skipped_reason(&plan, RetrievalChannel::Recency),
            Some("temporal_phrase_without_filter_ranks_on_content")
        );
    }

    #[test]
    fn month_scoped_order_question_uses_temporal_route() {
        let plan = plan("Which vehicle did I take care of first in February, the bike or the car?");
        assert_eq!(plan.primary_intent, RetrievalIntent::Temporal);
        assert_eq!(plan.lexical_mode, LexicalMode::WebsearchOr);
        assert!(plan.channel_enabled(RetrievalChannel::Dense));
        // Policy v2: a temporal phrase without an explicit filter ranks on
        // content only; the time channels would rank by ingestion order.
        assert!(!plan.channel_enabled(RetrievalChannel::Temporal));
        assert!(!plan.channel_enabled(RetrievalChannel::Recency));
        assert_eq!(plan.budgets.temporal_candidates, 0);
        assert_eq!(
            skipped_reason(&plan, RetrievalChannel::Temporal),
            Some("temporal_phrase_without_filter_ranks_on_content")
        );
        assert_eq!(
            skipped_reason(&plan, RetrievalChannel::Recency),
            Some("temporal_phrase_without_filter_ranks_on_content")
        );
    }

    #[test]
    fn fully_quoted_lookup_remains_exact_phrase() {
        let plan = plan("\"refund policy\"");
        assert_eq!(plan.primary_intent, RetrievalIntent::ExactFactual);
        assert_eq!(plan.lexical_mode, LexicalMode::ExactPhrase);
        assert!(!plan.channel_enabled(RetrievalChannel::Dense));
    }

    #[test]
    fn relational_route_admits_seeded_graph_only() {
        let plan = plan("What is the relationship between checkout and billing failures?");
        assert_eq!(plan.primary_intent, RetrievalIntent::Relational);
        assert!(plan.channel_enabled(RetrievalChannel::GraphPpr));
        assert!(!plan.channel_enabled(RetrievalChannel::CommunitySummaries));
        assert!(!plan.channel_enabled(RetrievalChannel::ResearchDag));
    }

    #[test]
    fn global_route_uses_community_summaries_without_ppr() {
        let plan = plan("What are the key themes across the company?");
        assert_eq!(plan.primary_intent, RetrievalIntent::GlobalSynthesis);
        assert!(plan.channel_enabled(RetrievalChannel::CommunitySummaries));
        assert!(!plan.channel_enabled(RetrievalChannel::GraphPpr));
    }

    #[test]
    fn research_route_requires_independent_citation_verifier() {
        let plan = plan("Research the launch failures with citations");
        assert_eq!(plan.primary_intent, RetrievalIntent::Research);
        assert!(plan.channel_enabled(RetrievalChannel::ResearchDag));
        assert!(plan.channel_enabled(RetrievalChannel::CitationVerifier));
        assert_eq!(plan.budgets.research_workers, 4);
    }

    #[test]
    fn explicit_filters_suppress_community_summaries_on_global_route() {
        let plan = build_adaptive_retrieval_plan(AdaptiveRetrievalRequest {
            query: "key themes across the company",
            intent_override: Some(RetrievalIntent::GlobalSynthesis),
            has_temporal_filters: true,
            output_limit: 10,
        });
        assert_eq!(plan.primary_intent, RetrievalIntent::GlobalSynthesis);
        assert!(!plan.channel_enabled(RetrievalChannel::CommunitySummaries));
        assert_eq!(plan.budgets.community_summaries, 0);
        let reason = plan
            .channels
            .iter()
            .find(|decision| decision.channel == RetrievalChannel::CommunitySummaries)
            .map(|decision| decision.reason_code.as_str());
        assert_eq!(
            reason,
            Some("bitemporal_filters_bypass_community_summaries")
        );
        assert!(plan.channel_enabled(RetrievalChannel::Temporal));
    }

    #[test]
    fn explicit_override_is_validated_and_wins() {
        assert_eq!(
            RetrievalIntent::parse_override(Some("global")),
            Ok(Some(RetrievalIntent::GlobalSynthesis))
        );
        assert!(RetrievalIntent::parse_override(Some("magic")).is_err());
        let plan = build_adaptive_retrieval_plan(AdaptiveRetrievalRequest {
            query: "refund policy",
            intent_override: Some(RetrievalIntent::Research),
            has_temporal_filters: false,
            output_limit: 10,
        });
        assert_eq!(plan.primary_intent, RetrievalIntent::Research);
        assert!(plan.classifier.explicit_override);
    }

    #[test]
    fn plan_is_serializable_with_policy_version() {
        let value = serde_json::to_value(plan("who owns billing?")).expect("serialize plan");
        assert_eq!(value["policy_version"], ADAPTIVE_RETRIEVAL_POLICY_VERSION);
        assert_eq!(value["primary_intent"], "exact_factual");
    }
}
