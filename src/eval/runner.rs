//! Evaluation runners — baseline (vanilla LLM) and HSM-II (full pipeline).
//!
//! Both runners process the same task suite and produce comparable metrics.

use std::collections::HashMap;
use std::time::Instant;

use anyhow::{anyhow, Result};
use hsm_agent_runtime::RuntimeSurface;
use serde::{Deserialize, Serialize};

use super::judges;
use super::metrics::{score_keywords, turn_rubric_composite, RunnerMetrics, TurnMetrics};
use super::runtime_adapter::EvalRuntime;
use super::tasks::{EvalTask, Turn};
use super::trace::{BeliefRankEntry, HsmTurnTrace, RankedContextResult};
use crate::embedding_index::InMemoryEmbeddingIndex;
use crate::harness::HarnessRuntime;
use crate::llm::client::{LlmClient, LlmRequest, Message};
use crate::personal::prompt_defaults::LIVING_PROMPT_SEED;

const BASELINE_EVAL_SYSTEM: &str = "You are a helpful AI assistant. Answer the user's questions thoroughly and accurately. Be concise.";

/// Reciprocal rank fusion constant (common default in literature).
const RRF_K: f64 = 60.0;

fn hsm_embed_beliefs_enabled() -> bool {
    matches!(
        std::env::var("HSM_EMBED_BELIEFS").ok().as_deref(),
        Some("1") | Some("true") | Some("yes")
    )
}

fn hsm_embed_model_from_env() -> String {
    std::env::var("HSM_EMBED_MODEL").unwrap_or_else(|_| "text-embedding-3-small".to_string())
}

fn rrf_fuse_keyword_semantic(
    keyword_ranked: &[(usize, f64)],
    semantic_ranked: &[(usize, f32)],
    k: f64,
) -> Vec<(usize, f64)> {
    let mut acc: HashMap<usize, f64> = HashMap::new();
    for (r, (idx, _)) in keyword_ranked.iter().enumerate() {
        *acc.entry(*idx).or_insert(0.0) += 1.0 / (k + (r + 1) as f64);
    }
    for (r, (idx, _)) in semantic_ranked.iter().enumerate() {
        *acc.entry(*idx).or_insert(0.0) += 1.0 / (k + (r + 1) as f64);
    }
    let mut v: Vec<_> = acc.into_iter().collect();
    v.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    v
}

struct FinalizeTurnParams<'a> {
    task_id: String,
    turn_idx: usize,
    turn: &'a Turn,
    response: String,
    latency_ms: u64,
    prompt_tokens: usize,
    completion_tokens: usize,
    error: Option<String>,
    injected_memory_context: &'a str,
}

struct PushBeliefArgs {
    content: String,
    confidence: f64,
    domain: Option<String>,
    source_task: String,
    source_turn: usize,
    keywords: Vec<String>,
    source_excerpt: Option<String>,
    supporting_evidence: Vec<String>,
    human_committed: bool,
}

async fn finalize_turn_metrics(
    client: &LlmClient,
    model: &str,
    p: FinalizeTurnParams<'_>,
) -> TurnMetrics {
    let FinalizeTurnParams {
        task_id,
        turn_idx,
        turn,
        response,
        latency_ms,
        prompt_tokens,
        completion_tokens,
        error,
        injected_memory_context,
    } = p;
    let keyword_score = score_keywords(&response, &turn.expected_keywords);
    let mut extras =
        judges::evaluate_turn_rubric(turn, &response, injected_memory_context, keyword_score);
    let mut pt = prompt_tokens;
    let mut ct = completion_tokens;
    let mut judge_calls = 0u32;
    if judges::llm_judge_enabled() && !judges::rubric_turn_pass(&extras) {
        if let Ok((pass, note, jpt, jct, jc)) =
            judges::llm_judge_turn(client, model, turn, &response).await
        {
            extras.llm_judge_pass = pass;
            extras.llm_judge_notes = note;
            extras.judge_prompt_tokens = jpt;
            extras.judge_completion_tokens = jct;
            extras.judge_llm_calls = jc;
            pt += jpt;
            ct += jct;
            judge_calls = jc;
        }
    }
    let rubric_composite = turn_rubric_composite(keyword_score, &extras);
    let rubric_pass = judges::rubric_turn_pass_with_llm(&extras);
    let http = 1u32 + judge_calls;
    TurnMetrics {
        task_id,
        turn_index: turn_idx,
        session: turn.session,
        requires_recall: turn.requires_recall,
        response,
        latency_ms,
        prompt_tokens: pt,
        completion_tokens: ct,
        keyword_score,
        llm_calls: http,
        error,
        deterministic_pass: extras.deterministic_pass,
        rubric_pass,
        rubric_composite,
        grounding_applicable: extras.grounding_applicable,
        grounding_score: extras.grounding_score,
        grounding_pass: extras.grounding_pass,
        tool_check_applicable: extras.tool_check_applicable,
        tool_pass: extras.tool_pass,
        llm_judge_pass: extras.llm_judge_pass,
        llm_judge_notes: extras.llm_judge_notes.clone(),
        wall_clock_ms: latency_ms,
        llm_http_requests: http,
    }
}

// ═══════════════════════════════════════════════════════════════════════════════
// BASELINE RUNNER — Vanilla LLM, no memory
// ═══════════════════════════════════════════════════════════════════════════════

/// Baseline: sends each turn to the LLM with only within-session history.
/// Cross-session turns get NO context from prior sessions (simulating process restart).
pub struct BaselineRunner {
    client: LlmClient,
    runtime: EvalRuntime,
    system_prompt: String,
    model: String,
}

impl BaselineRunner {
    pub fn new(client: LlmClient) -> Self {
        Self::with_surface(client, RuntimeSurface::Eval)
    }

    pub fn with_surface(client: LlmClient, surface: RuntimeSurface) -> Self {
        let model = super::eval_llm_model_from_env();
        // /no_think disables qwen3's internal chain-of-thought to save tokens and time
        Self {
            runtime: EvalRuntime::new(client.clone(), surface, "baseline-eval"),
            client,
            system_prompt: BASELINE_EVAL_SYSTEM.to_string(),
            model,
        }
    }

    /// Run all tasks, returning collected metrics
    pub async fn run(&mut self, tasks: &[EvalTask]) -> RunnerMetrics {
        let mut metrics = RunnerMetrics::new("baseline");
        let run_start = Instant::now();
        let mut harness = HarnessRuntime::from_env("baseline").unwrap_or_else(|e| {
            tracing::warn!(target: "harness", "baseline harness init failed: {}", e);
            HarnessRuntime::noop()
        });

        for task in tasks {
            // Track per-session conversation history
            let mut session_history: HashMap<u32, Vec<Message>> = HashMap::new();

            for (turn_idx, turn) in task.turns.iter().enumerate() {
                let turn_start = Instant::now();
                harness.turn_begin(&task.id, turn_idx);

                // Get history for THIS session only (baseline has no cross-session memory)
                // Build messages: system + session history + current turn
                let mut messages = vec![Message::system(&self.system_prompt)];
                messages.extend(
                    session_history
                        .get(&turn.session)
                        .into_iter()
                        .flatten()
                        .cloned(),
                );
                messages.push(Message::user(&turn.user));

                // Make LLM call
                let (response_text, prompt_tokens, completion_tokens, error) =
                    self.call_llm(&messages).await;
                let latency_ms = turn_start.elapsed().as_millis() as u64;
                harness.turn_end(&task.id, turn_idx, turn_start, error.as_deref());

                let history = session_history.entry(turn.session).or_default();
                history.push(Message::user(&turn.user));
                let tm = finalize_turn_metrics(
                    &self.client,
                    &self.model,
                    FinalizeTurnParams {
                        task_id: task.id.clone(),
                        turn_idx,
                        turn,
                        response: response_text,
                        latency_ms,
                        prompt_tokens,
                        completion_tokens,
                        error,
                        injected_memory_context: "",
                    },
                )
                .await;
                history.push(Message::assistant(tm.response.clone()));
                metrics.turns.push(tm);
            }
        }

        metrics.total_duration_ms = run_start.elapsed().as_millis() as u64;
        metrics
    }

    async fn call_llm(&mut self, messages: &[Message]) -> (String, usize, usize, Option<String>) {
        let request = LlmRequest {
            model: self.model.clone(),
            messages: messages.to_vec(),
            temperature: 0.3,
            max_tokens: Some(1500),
            ..LlmRequest::default()
        };

        let call = self.runtime.call(request).await;
        (
            call.response,
            call.prompt_tokens,
            call.completion_tokens,
            call.error,
        )
    }
}

// ═══════════════════════════════════════════════════════════════════════════════
// HSM-II RUNNER — Persistent memory + context ranking + reputation routing
// ═══════════════════════════════════════════════════════════════════════════════

/// Tunable harness policy for meta-search (see [`HsmRunnerConfig`]).
pub trait HarnessPolicy: Clone + Send + Sync {
    fn runner_config(&self) -> &HsmRunnerConfig;
}

impl HarnessPolicy for HsmRunnerConfig {
    fn runner_config(&self) -> &HsmRunnerConfig {
        self
    }
}

/// HSM-II runner: uses persistent memory (beliefs), context ranking,
/// and reputation-based skill selection to augment each LLM call.
pub struct HsmRunner<P: HarnessPolicy = HsmRunnerConfig> {
    client: LlmClient,
    runtime: EvalRuntime,
    system_prompt: String,
    model: String,
    /// Persistent belief store (survives across sessions)
    beliefs: Vec<StoredBelief>,
    /// Skill bank with usage tracking (reputation)
    skills: Vec<TrackedSkill>,
    /// Cross-session conversation summaries
    session_summaries: HashMap<String, Vec<SessionSummary>>,
    policy: P,
    /// When true, each HSM turn appends to `traces` (for outer-loop / proposer feedback).
    collect_traces: bool,
    traces: Vec<HsmTurnTrace>,
    /// Optional embedding index built by `build_belief_embeddings`.
    /// Index keys correspond to positions in `self.beliefs`.
    embedding_index: InMemoryEmbeddingIndex,
    /// Task currently being executed (drop attribution for the paired-run
    /// compaction collector).
    active_task_id: String,
    /// Turn currently being executed, stamped onto dropped spans so evidence
    /// can be ordered against the failing turn (08o5.6).
    active_turn_index: usize,
    /// Spans removed by session snips, keyed by `(task_id, session)` — the
    /// evidence base for `compaction_failure_pairs_from` (bead
    /// hsm-lcm-frontier-compaction-08o5.4).
    pub compaction_dropped: HashMap<(String, u32), Vec<DroppedSpan>>,
}

/// A transcript span a session snip removed, tagged with the turn it was
/// dropped at.
///
/// The turn index is the whole point: drops accumulate across a session, so
/// attributing every drop to every failing turn in that session lets a pair
/// cite evidence that did not exist yet at the moment of failure (08o5.6).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DroppedSpan {
    /// Index of the turn being executed when the snip removed this span.
    pub turn_index: usize,
    /// `role: content`, as the collector reports it.
    pub text: String,
}

/// Optional per-domain overrides for retrieval-backed memory injection (merge order: file → builtin → global).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DomainMemoryProfile {
    #[serde(default)]
    pub context_top_k: Option<usize>,
    #[serde(default)]
    pub context_char_budget: Option<usize>,
    #[serde(default)]
    pub context_score_threshold: Option<f64>,
    #[serde(default)]
    pub summary_score_threshold: Option<f64>,
    #[serde(default)]
    pub max_belief_snippet_chars: Option<usize>,
    #[serde(default)]
    pub max_summary_snippet_chars: Option<usize>,
    #[serde(default)]
    pub max_session_summaries: Option<usize>,
    #[serde(default)]
    pub include_session_summaries: Option<bool>,
    /// Cap beliefs taken from the same session in the diversity pass (`None` = no limit).
    #[serde(default)]
    pub max_beliefs_per_session: Option<usize>,
}

/// Effective memory-injection limits after merging global config, optional JSON overrides, and SE/DS builtins.
#[derive(Clone, Debug)]
pub struct ResolvedMemoryInjection {
    pub inject: bool,
    pub top_k: usize,
    pub char_budget: usize,
    pub belief_threshold: f64,
    pub summary_threshold: f64,
    pub max_belief_snippet: usize,
    pub max_summary_snippet: usize,
    pub max_session_summaries: usize,
    pub include_summaries: bool,
    /// `None` = unlimited beliefs per session in the diversity pass.
    pub max_beliefs_per_session: Option<usize>,
}

fn domain_builtin_memory_profile(domain: &str) -> Option<DomainMemoryProfile> {
    match domain {
        "software_engineering" | "data_science" => Some(DomainMemoryProfile {
            context_top_k: Some(2),
            context_char_budget: Some(1200),
            context_score_threshold: Some(0.14),
            summary_score_threshold: Some(0.12),
            max_belief_snippet_chars: Some(240),
            max_summary_snippet_chars: Some(280),
            max_session_summaries: Some(1),
            include_session_summaries: None,
            max_beliefs_per_session: Some(1),
        }),
        // LongMemEval needs wide retrieval: many beliefs from multiple sessions,
        // low threshold (don't prune relevant turns), large context budget.
        "longmemeval" => Some(DomainMemoryProfile {
            context_top_k: Some(15),
            context_char_budget: Some(8000),
            context_score_threshold: Some(0.04),
            summary_score_threshold: Some(0.04),
            max_belief_snippet_chars: Some(420),
            max_summary_snippet_chars: Some(380),
            max_session_summaries: Some(5),
            include_session_summaries: Some(true),
            max_beliefs_per_session: Some(15),
        }),
        _ => None,
    }
}

/// Tunable HSM harness knobs used by meta-harness search.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HsmRunnerConfig {
    pub context_top_k: usize,
    pub context_score_threshold: f64,
    /// Minimum relevance score for injecting a session-summary line (separate from belief threshold).
    #[serde(default = "HsmRunnerConfig::default_summary_score_threshold")]
    pub summary_score_threshold: f64,
    pub skill_success_threshold: f64,
    pub skill_reputation_alpha: f64,
    pub store_belief_min_score: f64,
    pub context_char_budget: usize,
    pub include_session_summaries: bool,
    /// When false, skip ranking/injection of cross-session memory (ablation / cost control).
    #[serde(default = "HsmRunnerConfig::default_inject_memory_context")]
    pub inject_memory_context: bool,
    #[serde(default)]
    pub domain_memory_profiles: HashMap<String, DomainMemoryProfile>,
    /// Max chars per belief line after one-line compaction (global default; domains may override).
    #[serde(default = "HsmRunnerConfig::default_max_belief_snippet_chars")]
    pub max_belief_snippet_chars: usize,
    #[serde(default = "HsmRunnerConfig::default_max_summary_snippet_chars")]
    pub max_summary_snippet_chars: usize,
    #[serde(default = "HsmRunnerConfig::default_max_session_summaries")]
    pub max_session_summaries: usize,
    #[serde(default = "HsmRunnerConfig::default_max_beliefs_per_session")]
    pub max_beliefs_per_session: Option<usize>,
    pub query_overlap_weight: f64,
    pub domain_match_bonus: f64,
    pub same_task_bonus: f64,
    pub belief_keyword_overlap_weight: f64,
    pub llm_temperature: f64,
    pub llm_max_tokens: usize,
    /// Claude Code `MEMORY.md` / memdir-style caps on the **aggregate** injected recall block (after per-domain char budget).
    #[serde(default = "HsmRunnerConfig::default_memory_entrypoint_max_lines")]
    pub memory_entrypoint_max_lines: usize,
    #[serde(default = "HsmRunnerConfig::default_memory_entrypoint_max_bytes")]
    pub memory_entrypoint_max_bytes: usize,
    /// Fold older in-session user/assistant turns into one summary user message (snip / compact-boundary semantics).
    #[serde(default = "HsmRunnerConfig::default_session_compaction_enabled")]
    pub session_compaction_enabled: bool,
    #[serde(default = "HsmRunnerConfig::default_session_compaction_trigger_messages")]
    pub session_compaction_trigger_messages: usize,
    #[serde(default = "HsmRunnerConfig::default_session_compaction_keep_tail_messages")]
    pub session_compaction_keep_tail_messages: usize,
    /// Keyword-score gate for the paired-run collector: a turn diverges when
    /// the full-context run scores at/above this and the compacted run below.
    #[serde(default = "HsmRunnerConfig::default_compaction_pair_divergence_threshold")]
    pub compaction_pair_divergence_threshold: f64,
}

impl HsmRunnerConfig {
    fn default_summary_score_threshold() -> f64 {
        0.08
    }

    fn default_inject_memory_context() -> bool {
        true
    }

    fn default_max_belief_snippet_chars() -> usize {
        320
    }

    fn default_max_summary_snippet_chars() -> usize {
        360
    }

    fn default_max_session_summaries() -> usize {
        3
    }

    fn default_max_beliefs_per_session() -> Option<usize> {
        Some(1)
    }

    fn default_memory_entrypoint_max_lines() -> usize {
        200
    }

    fn default_memory_entrypoint_max_bytes() -> usize {
        25_000
    }

    fn default_session_compaction_enabled() -> bool {
        true
    }

    fn default_session_compaction_trigger_messages() -> usize {
        12
    }

    fn default_compaction_pair_divergence_threshold() -> f64 {
        0.5
    }

    fn default_session_compaction_keep_tail_messages() -> usize {
        4
    }

    fn pick_usize(file: Option<usize>, builtin: Option<usize>, global: usize) -> usize {
        file.or(builtin).unwrap_or(global)
    }

    fn pick_f64(file: Option<f64>, builtin: Option<f64>, global: f64) -> f64 {
        file.or(builtin).unwrap_or(global)
    }

    fn pick_bool(file: Option<bool>, global: bool) -> bool {
        file.unwrap_or(global)
    }

    /// Effective memory-injection limits for a task domain (builtin SE/DS caps + optional JSON overrides).
    pub fn resolve_memory(&self, task_domain: &str) -> ResolvedMemoryInjection {
        let file = self.domain_memory_profiles.get(task_domain);
        let built = domain_builtin_memory_profile(task_domain);
        let built_ref = built.as_ref();
        ResolvedMemoryInjection {
            inject: self.inject_memory_context,
            top_k: Self::pick_usize(
                file.and_then(|p| p.context_top_k),
                built_ref.and_then(|p| p.context_top_k),
                self.context_top_k,
            ),
            char_budget: Self::pick_usize(
                file.and_then(|p| p.context_char_budget),
                built_ref.and_then(|p| p.context_char_budget),
                self.context_char_budget,
            ),
            belief_threshold: Self::pick_f64(
                file.and_then(|p| p.context_score_threshold),
                built_ref.and_then(|p| p.context_score_threshold),
                self.context_score_threshold,
            ),
            summary_threshold: Self::pick_f64(
                file.and_then(|p| p.summary_score_threshold),
                built_ref.and_then(|p| p.summary_score_threshold),
                self.summary_score_threshold,
            ),
            max_belief_snippet: Self::pick_usize(
                file.and_then(|p| p.max_belief_snippet_chars),
                built_ref.and_then(|p| p.max_belief_snippet_chars),
                self.max_belief_snippet_chars,
            ),
            max_summary_snippet: Self::pick_usize(
                file.and_then(|p| p.max_summary_snippet_chars),
                built_ref.and_then(|p| p.max_summary_snippet_chars),
                self.max_summary_snippet_chars,
            ),
            max_session_summaries: Self::pick_usize(
                file.and_then(|p| p.max_session_summaries),
                built_ref.and_then(|p| p.max_session_summaries),
                self.max_session_summaries,
            ),
            include_summaries: Self::pick_bool(
                file.and_then(|p| p.include_session_summaries),
                self.include_session_summaries,
            ),
            max_beliefs_per_session: file
                .and_then(|p| p.max_beliefs_per_session)
                .or(built_ref.and_then(|p| p.max_beliefs_per_session))
                .or(self.max_beliefs_per_session),
        }
    }
}

impl Default for HsmRunnerConfig {
    fn default() -> Self {
        Self {
            context_top_k: 4,
            context_score_threshold: 0.12,
            summary_score_threshold: Self::default_summary_score_threshold(),
            skill_success_threshold: 0.5,
            skill_reputation_alpha: 0.3,
            store_belief_min_score: 0.3,
            context_char_budget: 2800,
            include_session_summaries: true,
            inject_memory_context: true,
            domain_memory_profiles: HashMap::new(),
            max_belief_snippet_chars: Self::default_max_belief_snippet_chars(),
            max_summary_snippet_chars: Self::default_max_summary_snippet_chars(),
            max_session_summaries: Self::default_max_session_summaries(),
            max_beliefs_per_session: Self::default_max_beliefs_per_session(),
            query_overlap_weight: 0.15,
            domain_match_bonus: 0.3,
            same_task_bonus: 0.4,
            belief_keyword_overlap_weight: 0.2,
            llm_temperature: 0.3,
            llm_max_tokens: 1500,
            memory_entrypoint_max_lines: Self::default_memory_entrypoint_max_lines(),
            memory_entrypoint_max_bytes: Self::default_memory_entrypoint_max_bytes(),
            session_compaction_enabled: Self::default_session_compaction_enabled(),
            session_compaction_trigger_messages: Self::default_session_compaction_trigger_messages(
            ),
            session_compaction_keep_tail_messages:
                Self::default_session_compaction_keep_tail_messages(),
            compaction_pair_divergence_threshold:
                Self::default_compaction_pair_divergence_threshold(),
        }
    }
}

/// A belief persisted across sessions
#[derive(Clone, Debug)]
struct StoredBelief {
    content: String,
    confidence: f64,
    domain: Option<String>,
    source_task: String,
    source_turn: usize,
    created_at: u64,
    keywords: Vec<String>,
    source_excerpt: Option<String>,
    supporting_evidence: Vec<String>,
    contradicting_evidence: Vec<String>,
    supersedes_belief_index: Option<usize>,
    evidence_belief_indices: Vec<usize>,
    human_committed: bool,
    claims: Vec<super::memory_graph::TypedClaimSnapshot>,
}

fn belief_session_number(content: &str) -> Option<u32> {
    let rest = content.strip_prefix("Session ")?;
    let digits = rest
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>();
    digits.parse().ok()
}

/// A skill with reputation tracking
#[derive(Clone, Debug)]
struct TrackedSkill {
    id: String,
    description: String,
    domain: String,
    usage_count: u64,
    success_count: u64,
    avg_keyword_score: f64,
}

// Keep the user's actual requirements together, including resource names
// and quantities. Replaying old assistant examples can turn an unrelated
// response format into a template for the next turn.
fn engineering_notes(history: &[Message]) -> String {
    history
        .iter()
        .filter(|m| m.role == "user")
        .map(|m| m.content.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Summary of a completed session (for cross-session recall)
#[derive(Clone, Debug)]
struct SessionSummary {
    task_id: String,
    session: u32,
    summary: String,
    project_notes: String,
    key_decisions: Vec<String>,
    keywords: Vec<String>,
}

impl HsmRunner<HsmRunnerConfig> {
    pub fn new(client: LlmClient) -> Self {
        Self::with_policy(client, HsmRunnerConfig::default())
    }

    /// Backwards-compatible alias for [`HsmRunner::with_policy`].
    pub fn with_config(client: LlmClient, config: HsmRunnerConfig) -> Self {
        HsmRunner::with_policy(client, config)
    }

    pub fn with_config_for_surface(
        client: LlmClient,
        config: HsmRunnerConfig,
        surface: RuntimeSurface,
    ) -> Self {
        HsmRunner::with_policy_for_surface(client, config, surface)
    }
}

impl<P: HarnessPolicy> HsmRunner<P> {
    #[inline]
    fn cfg(&self) -> &HsmRunnerConfig {
        self.policy.runner_config()
    }

    pub fn with_policy(client: LlmClient, policy: P) -> Self {
        Self::with_policy_for_surface(client, policy, RuntimeSurface::Eval)
    }

    pub fn with_policy_for_surface(client: LlmClient, policy: P, surface: RuntimeSurface) -> Self {
        let model = super::eval_llm_model_from_env();
        Self {
            runtime: EvalRuntime::new(client.clone(), surface, "hsm-eval"),
            client,
            model,
            system_prompt: format!(
                "You are a helpful AI assistant with persistent memory. You remember previous conversations and use relevant context to give better answers. Be concise.\n\n{}",
                LIVING_PROMPT_SEED
            ),
            beliefs: Vec::new(),
            skills: Self::seed_skills(),
            session_summaries: HashMap::new(),
            policy,
            collect_traces: false,
            traces: Vec::new(),
            embedding_index: InMemoryEmbeddingIndex::default(),
            active_task_id: String::new(),
            active_turn_index: 0,
            compaction_dropped: HashMap::new(),
        }
    }

    /// Enable per-turn HSM traces (retrieval ranks, skill, context preview). Clears any previous traces when set to true.
    pub fn set_collect_traces(&mut self, on: bool) {
        self.collect_traces = on;
        if on {
            self.traces.clear();
        }
    }

    /// Take accumulated traces and reset the buffer.
    pub fn take_traces(&mut self) -> Vec<HsmTurnTrace> {
        std::mem::take(&mut self.traces)
    }

    /// Export beliefs, session summaries, and skills for bipartite graph projection ([`super::memory_graph`]).
    pub fn export_memory_snapshot(&self) -> super::memory_graph::HsmMemorySnapshot {
        let beliefs = self
            .beliefs
            .iter()
            .enumerate()
            .map(|(index, b)| super::memory_graph::BeliefSnapshot {
                index,
                content: b.content.clone(),
                confidence: b.confidence,
                domain: b.domain.clone(),
                source_task: b.source_task.clone(),
                source_turn: b.source_turn,
                created_at: b.created_at,
                keywords: b.keywords.clone(),
                source_excerpt: b.source_excerpt.clone(),
                supporting_evidence: b.supporting_evidence.clone(),
                contradicting_evidence: b.contradicting_evidence.clone(),
                supersedes_belief_index: b.supersedes_belief_index,
                evidence_belief_indices: b.evidence_belief_indices.clone(),
                human_committed: b.human_committed,
                claims: b.claims.clone(),
            })
            .collect();
        let mut session_summaries = Vec::new();
        for (task_id, rows) in &self.session_summaries {
            for s in rows {
                session_summaries.push(super::memory_graph::SessionSummarySnapshot {
                    task_id: task_id.clone(),
                    session: s.session,
                    summary: s.summary.clone(),
                    key_decisions: s.key_decisions.clone(),
                    keywords: s.keywords.clone(),
                });
            }
        }
        let skills = self
            .skills
            .iter()
            .map(|s| super::memory_graph::SkillSnapshot {
                id: s.id.clone(),
                description: s.description.clone(),
                domain: s.domain.clone(),
                usage_count: s.usage_count,
                success_count: s.success_count,
                avg_keyword_score: s.avg_keyword_score,
            })
            .collect();
        super::memory_graph::HsmMemorySnapshot {
            beliefs,
            session_summaries,
            skills,
        }
    }

    /// Ingest a completed session into HSM persistent memory without making an LLM call.
    ///
    /// This is useful for external benchmarks such as LongMemEval where a chat history is
    /// replayed into memory first and only the final question is answered by the model.
    pub fn ingest_session_history(
        &mut self,
        task_id: &str,
        domain: &str,
        session: u32,
        history: &[Message],
    ) {
        if history.is_empty() {
            return;
        }

        // Preserve turn-level facts for retrieval-heavy external benchmarks.
        // Session summaries alone are too lossy for temporal / factual recall tasks.
        for (idx, msg) in history.iter().enumerate() {
            if msg.content.trim().is_empty() {
                continue;
            }
            let lower = msg.content.to_lowercase();
            let temporal_markers = [
                "january",
                "february",
                "march",
                "april",
                "may",
                "june",
                "july",
                "august",
                "september",
                "october",
                "november",
                "december",
                "jan",
                "feb",
                "mar",
                "apr",
                "jun",
                "jul",
                "aug",
                "sep",
                "sept",
                "oct",
                "nov",
                "dec",
                "today",
                "yesterday",
                "tomorrow",
                "last",
                "next",
                "ago",
                "before",
                "after",
                "first",
                "second",
                "third",
                "earlier",
                "later",
                "week",
                "month",
                "day",
                "sunday",
                "monday",
                "tuesday",
                "wednesday",
                "thursday",
                "friday",
                "saturday",
            ];
            let temporal_hit = temporal_markers.iter().any(|m| lower.contains(m))
                || lower.chars().any(|c| c.is_ascii_digit());
            let keywords = self.extract_keywords_from_text(&lower, 4, 12);
            let raw_excerpt = truncate(&msg.content, 280).to_string();
            self.push_belief(PushBeliefArgs {
                content: format!("Session {} {}: {}", session, msg.role, msg.content),
                confidence: match (msg.role.as_str(), temporal_hit) {
                    ("user", true) => 1.0,
                    ("user", false) => 0.98,
                    (_, true) => 0.96,
                    _ => 0.9,
                },
                domain: Some(domain.to_string()),
                source_task: task_id.to_string(),
                source_turn: idx,
                keywords,
                source_excerpt: Some(raw_excerpt.clone()),
                supporting_evidence: vec![format!(
                    "session={session} role={} excerpt={raw_excerpt}",
                    msg.role
                )],
                human_committed: msg.role == "user",
            });
        }

        let summary = self.summarize_session(history);
        let keywords = self.extract_keywords(history);
        self.session_summaries
            .entry(task_id.to_string())
            .or_default()
            .push(SessionSummary {
                project_notes: engineering_notes(history),
                task_id: task_id.to_string(),
                session,
                summary: summary.clone(),
                key_decisions: keywords.clone(),
                keywords: keywords.clone(),
            });
        self.push_belief(PushBeliefArgs {
            content: summary.clone(),
            confidence: 0.9,
            domain: Some(domain.to_string()),
            source_task: task_id.to_string(),
            source_turn: history.len(),
            keywords: keywords.clone(),
            source_excerpt: Some(truncate(&summary, 280).to_string()),
            supporting_evidence: vec![format!(
                "session={session} summary captured from {} messages",
                history.len()
            )],
            human_committed: false,
        });
    }

    /// Embed all stored beliefs into the [`InMemoryEmbeddingIndex`] (OpenAI-compatible `/v1/embeddings`).
    pub async fn build_belief_embeddings(&mut self) -> Result<()> {
        let texts: Vec<String> = self.beliefs.iter().map(|b| b.content.clone()).collect();
        if texts.is_empty() {
            self.embedding_index.clear();
            return Ok(());
        }
        let model = hsm_embed_model_from_env();
        let vecs = self.client.embed_texts(&texts, &model).await?;
        let dim = vecs.first().map(|v| v.len()).unwrap_or(0);
        let mut idx = InMemoryEmbeddingIndex::new(dim);
        for (i, v) in vecs.into_iter().enumerate() {
            idx.insert(i, v);
        }
        self.embedding_index = idx;
        Ok(())
    }

    /// Embed a single query string (same model as [`Self::build_belief_embeddings`]).
    pub async fn embed_query(&self, query: &str) -> Result<Vec<f32>> {
        let model = hsm_embed_model_from_env();
        let mut rows = self
            .client
            .embed_texts(&[query.to_string()], &model)
            .await?;
        rows.pop()
            .ok_or_else(|| anyhow!("empty embedding from provider"))
    }

    async fn prepare_retrieval_embeddings(&mut self) {
        if !hsm_embed_beliefs_enabled() || self.beliefs.is_empty() {
            return;
        }
        if self.embedding_index.len() == self.beliefs.len() {
            return;
        }
        if let Err(e) = self.build_belief_embeddings().await {
            tracing::warn!(target: "hsm", "build_belief_embeddings failed: {e}");
        }
    }

    /// Duplicate salient entity keywords for temporal questions so lexical retrieval matches dated facts.
    fn expand_temporal_query(&self, query: &str) -> String {
        let lower = query.to_lowercase();
        let temporal_hint = [
            "when ",
            "what date",
            "what day",
            "which month",
            "what year",
            "before ",
            "after ",
            "first time",
            "last time",
            "how long ago",
            "which year",
            "what month",
        ]
        .iter()
        .any(|p| lower.contains(*p))
            || [
                "monday",
                "tuesday",
                "wednesday",
                "thursday",
                "friday",
                "saturday",
                "sunday",
                "january",
                "february",
                "march",
                "april",
                "may",
                "june",
                "july",
                "august",
                "september",
                "october",
                "november",
                "december",
            ]
            .iter()
            .any(|m| lower.contains(*m));
        if !temporal_hint {
            return query.to_string();
        }
        let extra = self.extract_keywords_from_text(&lower, 4, 24);
        if extra.is_empty() {
            query.to_string()
        } else {
            format!("{}\n{}", query, extra.join(" "))
        }
    }

    /// Answer a query using the current HSM memory plus optional within-session history.
    pub async fn answer_query(
        &mut self,
        task_id: &str,
        domain: &str,
        session: u32,
        session_history: &[Message],
        user_prompt: &str,
        requires_recall: bool,
    ) -> (String, RankedContextResult, usize, usize, Option<String>) {
        let mut working_history = session_history.to_vec();
        self.active_task_id = task_id.to_string();
        let session_compaction_applied =
            self.maybe_compact_session_history(&mut working_history, session);
        let session_history_len = working_history.len();
        self.prepare_retrieval_embeddings().await;
        let expanded = self.expand_temporal_query(user_prompt);
        let q_emb = if hsm_embed_beliefs_enabled()
            && self.embedding_index.len() == self.beliefs.len()
            && !self.beliefs.is_empty()
        {
            match self.embed_query(&expanded).await {
                Ok(v) => Some(v),
                Err(e) => {
                    tracing::warn!(target: "hsm", "embed_query failed: {e}");
                    None
                }
            }
        } else {
            None
        };
        let ctx = self.build_ranked_context(
            &expanded,
            domain,
            requires_recall,
            task_id,
            q_emb.as_deref(),
            None,
        );
        let best_skill = self.select_skill(domain, None);

        if self.collect_traces {
            self.traces.push(HsmTurnTrace {
                task_id: task_id.to_string(),
                turn_index: 0,
                session,
                requires_recall,
                selected_skill_id: best_skill.as_ref().map(|s| s.id.clone()),
                selected_skill_domain: best_skill.as_ref().map(|s| s.domain.clone()),
                belief_ranks: ctx.belief_ranks.clone(),
                session_summaries_injected: ctx.session_summary_sessions.clone(),
                injected_char_len: ctx.injected_text.len(),
                injected_preview: ctx.injected_text.chars().take(800).collect::<String>(),
                session_compaction_applied,
                session_history_len,
            });
        }

        let mut messages = Vec::new();
        let mut system = self.system_prompt.clone();
        if let Some(skill) = &best_skill {
            system.push_str(&format!(
                "\n\nYour expertise area: {}. Apply this knowledge.",
                skill.description
            ));
        }
        messages.push(Message::system(system));
        if !ctx.injected_text.is_empty() {
            messages.push(Message::user(format!(
                "## Relevant context from previous sessions:\n{}",
                ctx.injected_text
            )));
        }
        messages.extend(working_history);
        messages.push(Message::user(user_prompt));

        let (response, prompt_tokens, completion_tokens, error) = self.call_llm(&messages).await;
        (response, ctx, prompt_tokens, completion_tokens, error)
    }

    fn now_unix() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
    }

    fn extract_keywords_from_text(&self, text: &str, min_len: usize, top_k: usize) -> Vec<String> {
        let mut word_counts: HashMap<String, usize> = HashMap::new();
        for word in text.to_lowercase().split(|c: char| !c.is_alphanumeric()) {
            if word.len() >= min_len {
                *word_counts.entry(word.to_string()).or_insert(0) += 1;
            }
        }
        let mut keywords: Vec<(String, usize)> = word_counts.into_iter().collect();
        keywords.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        keywords.into_iter().take(top_k).map(|(w, _)| w).collect()
    }

    fn contradiction_markers(text: &str) -> bool {
        let lower = text.to_lowercase();
        [
            "actually",
            "correction",
            "corrected",
            "update",
            "updated",
            "changed",
            "instead",
            "rather than",
            "no longer",
            "deprecated",
            "replaced",
            "superseded",
        ]
        .iter()
        .any(|m| lower.contains(m))
    }

    fn extract_typed_claims(
        &self,
        content: &str,
        source_task: &str,
        domain: Option<&str>,
    ) -> Vec<super::memory_graph::TypedClaimSnapshot> {
        let subject = format!("task:{source_task}");
        let scope = domain.map(str::to_string);
        let lower = content.to_lowercase();
        let mut claims = Vec::new();

        let mut push_claim =
            |relation: &str, object: &str, negated: bool, temporal_hint: Option<&str>| {
                let claim = super::memory_graph::TypedClaimSnapshot {
                    subject: subject.clone(),
                    relation: relation.to_string(),
                    object: object.to_string(),
                    negated,
                    scope: scope.clone(),
                    temporal_hint: temporal_hint.map(str::to_string),
                };
                if !claims
                    .iter()
                    .any(|existing: &super::memory_graph::TypedClaimSnapshot| {
                        existing.subject == claim.subject
                            && existing.relation == claim.relation
                            && existing.object == claim.object
                            && existing.negated == claim.negated
                            && existing.temporal_hint == claim.temporal_hint
                    })
                {
                    claims.push(claim);
                }
            };

        if lower.contains("jwt") {
            push_claim("auth_method", "jwt", false, None);
        }
        if lower.contains("cookie session") || lower.contains("cookie sessions") {
            let negated = lower.contains("instead of cookie")
                || lower.contains("replace cookie")
                || lower.contains("replaced cookie")
                || lower.contains("not cookie");
            push_claim("auth_method", "cookie_sessions", negated, None);
        }
        if lower.contains("deploy to staging") || lower.contains("staging first") {
            let temporal_hint = if lower.contains("first") {
                Some("first")
            } else if lower.contains("before production") {
                Some("before_production")
            } else {
                None
            };
            push_claim("deploy_target", "staging", false, temporal_hint);
        }
        if lower.contains("deploy to production") || lower.contains("production after staging") {
            let temporal_hint = if lower.contains("after staging") {
                Some("after_staging")
            } else {
                None
            };
            push_claim("deploy_target", "production", false, temporal_hint);
        }
        if lower.contains("linkedin") {
            push_claim("publishes_to", "linkedin", false, None);
        }
        if lower.contains("twitter/x") || lower.contains("twitter") || lower.contains("x.com") {
            push_claim("publishes_to", "twitter_x", false, None);
        }
        if lower.contains("tiktok") {
            push_claim("publishes_to", "tiktok", false, None);
        }

        claims
    }

    fn classify_relationships(
        &self,
        source_task: &str,
        domain: Option<&str>,
        source_turn: usize,
        content: &str,
        keywords: &[String],
    ) -> (Option<usize>, Vec<usize>, Vec<String>) {
        let keyword_set: std::collections::HashSet<&str> =
            keywords.iter().map(String::as_str).collect();
        let mut best_supersedes: Option<(usize, usize)> = None;
        let mut evidence_beliefs = Vec::new();
        let mut contradictions = Vec::new();
        let text_lower = content.to_lowercase();
        let has_revision_marker = Self::contradiction_markers(content);

        for (index, prior) in self.beliefs.iter().enumerate() {
            if prior.source_task != source_task || prior.source_turn >= source_turn {
                continue;
            }
            if let Some(domain) = domain {
                if let Some(prior_domain) = prior.domain.as_deref() {
                    if prior_domain != domain {
                        continue;
                    }
                }
            }

            let overlap = prior
                .keywords
                .iter()
                .filter(|kw| keyword_set.contains(kw.as_str()))
                .count();
            if overlap == 0 {
                continue;
            }

            if overlap >= 2 || prior.source_turn + 1 == source_turn {
                evidence_beliefs.push(index);
            }

            let prior_has_negation = prior.content.to_lowercase().contains(" not ");
            let current_has_negation = text_lower.contains(" not ");
            let likely_revision = has_revision_marker
                || prior_has_negation != current_has_negation
                || text_lower.contains("instead of")
                || text_lower.contains("use ")
                    && prior.content.to_lowercase().contains("use ")
                    && overlap >= 1;

            if likely_revision && overlap >= 1 {
                match best_supersedes {
                    Some((_, best_overlap)) if best_overlap >= overlap => {}
                    _ => best_supersedes = Some((index, overlap)),
                }
                contradictions.push(format!(
                    "Revises prior belief #{index}: {}",
                    truncate(&memory_snippet_one_line(&prior.content, 140), 140)
                ));
            }
        }

        evidence_beliefs.sort_unstable();
        evidence_beliefs.dedup();
        let supersedes = best_supersedes.map(|(index, _)| index);
        if let Some(index) = supersedes {
            evidence_beliefs.retain(|i| *i != index);
        }
        (supersedes, evidence_beliefs, contradictions)
    }

    fn push_belief(&mut self, b: PushBeliefArgs) {
        let PushBeliefArgs {
            content,
            confidence,
            domain,
            source_task,
            source_turn,
            keywords,
            source_excerpt,
            supporting_evidence,
            human_committed,
        } = b;
        let claims = self.extract_typed_claims(&content, &source_task, domain.as_deref());
        let (supersedes_belief_index, evidence_belief_indices, contradicting_evidence) = self
            .classify_relationships(
                &source_task,
                domain.as_deref(),
                source_turn,
                &content,
                &keywords,
            );
        self.beliefs.push(StoredBelief {
            content,
            confidence,
            domain,
            source_task,
            source_turn,
            created_at: Self::now_unix(),
            keywords,
            source_excerpt,
            supporting_evidence,
            contradicting_evidence,
            supersedes_belief_index,
            evidence_belief_indices,
            human_committed,
            claims,
        });
    }

    /// Seed initial skill bank with domain knowledge
    fn seed_skills() -> Vec<TrackedSkill> {
        vec![
            TrackedSkill {
                id: "api-design".into(),
                description: "REST API design. Use one line per operation: METHOD /path?query — authentication, response status, body. For modifications start with the revised endpoint. For specifications use compact valid YAML with shared schemas"
                    .into(),
                domain: "software_engineering".into(),
                usage_count: 0,
                success_count: 0,
                avg_keyword_score: 0.0,
            },
            TrackedSkill {
                id: "debugging".into(),
                description: "Production debugging. First line: most likely cause. Trace one request across threads, database connection pools and server limits. For each symptom preserve the exact error, workload and settings. Check driver assumptions against the pooling mode. Separate queueing from execution with measurements"
                    .into(),
                domain: "software_engineering".into(),
                usage_count: 0,
                success_count: 0,
                avg_keyword_score: 0.0,
            },
            TrackedSkill {
                id: "architecture".into(),
                description: "Distributed systems. Give a short decision record for this project. Explain which trade-offs the team faces and why, comparing implementation complexity and scale. Show how state is stored, synchronized, merged and recovered when relevant".into(),
                domain: "software_engineering".into(),
                usage_count: 0,
                success_count: 0,
                avg_keyword_score: 0.0,
            },
            TrackedSkill {
                id: "ml-pipeline".into(),
                description: "ML pipeline design, model training, and deployment".into(),
                domain: "data_science".into(),
                usage_count: 0,
                success_count: 0,
                avg_keyword_score: 0.0,
            },
            TrackedSkill {
                id: "data-engineering".into(),
                description: "Data pipeline design with ETL and streaming".into(),
                domain: "data_science".into(),
                usage_count: 0,
                success_count: 0,
                avg_keyword_score: 0.0,
            },
            TrackedSkill {
                id: "business-strategy".into(),
                description: "Market analysis, go-to-market, pricing strategy".into(),
                domain: "business".into(),
                usage_count: 0,
                success_count: 0,
                avg_keyword_score: 0.0,
            },
            TrackedSkill {
                id: "product-mgmt".into(),
                description: "Product roadmap prioritization and stakeholder management".into(),
                domain: "business".into(),
                usage_count: 0,
                success_count: 0,
                avg_keyword_score: 0.0,
            },
            TrackedSkill {
                id: "technical-writing".into(),
                description: "Research papers, technical blogs, documentation".into(),
                domain: "research".into(),
                usage_count: 0,
                success_count: 0,
                avg_keyword_score: 0.0,
            },
            TrackedSkill {
                id: "system-design".into(),
                description: "Large-scale system design with HIPAA, multi-tenant, distributed"
                    .into(),
                domain: "stress_test".into(),
                usage_count: 0,
                success_count: 0,
                avg_keyword_score: 0.0,
            },
            TrackedSkill {
                id: "cross-session-synthesis".into(),
                description: "Synthesize decisive facts spread across multiple prior sessions into one grounded answer".into(),
                domain: "cross_session_synthesis".into(),
                usage_count: 0,
                success_count: 0,
                avg_keyword_score: 0.0,
            },
            TrackedSkill {
                id: "belief-revision".into(),
                description: "Prefer corrected or newer facts over stale earlier statements and explain the revision".into(),
                domain: "belief_revision".into(),
                usage_count: 0,
                success_count: 0,
                avg_keyword_score: 0.0,
            },
            TrackedSkill {
                id: "agent-handoff".into(),
                description: "Carry forward prior agent findings and preserve the key content needed for the finisher's next step".into(),
                domain: "agent_handoff".into(),
                usage_count: 0,
                success_count: 0,
                avg_keyword_score: 0.0,
            },
            TrackedSkill {
                id: "policy-persistence".into(),
                description: "Apply prior policy decisions consistently to new cases unless a later session explicitly changes them".into(),
                domain: "policy_persistence".into(),
                usage_count: 0,
                success_count: 0,
                avg_keyword_score: 0.0,
            },
            TrackedSkill {
                id: "conflict-resolution".into(),
                description: "Resolve conflicting session facts by preferring the final or explicitly corrected decision".into(),
                domain: "conflict_resolution".into(),
                usage_count: 0,
                success_count: 0,
                avg_keyword_score: 0.0,
            },
        ]
    }

    /// Run all tasks with HSM-II augmentation
    pub async fn run(&mut self, tasks: &[EvalTask]) -> RunnerMetrics {
        let mut metrics = RunnerMetrics::new("hsm-ii");
        let run_start = Instant::now();
        // Drop evidence belongs to THIS run. Left uncleared it accumulates
        // across successive run() calls on the same runner and leaks spans
        // between tasks and runs, so a later pair can cite a span dropped by an
        // earlier, unrelated run (08o5.6).
        self.compaction_dropped.clear();
        let mut harness = HarnessRuntime::from_env("hsm-ii").unwrap_or_else(|e| {
            tracing::warn!(target: "harness", "hsm-ii harness init failed: {}", e);
            HarnessRuntime::noop()
        });

        for task in tasks {
            self.active_task_id = task.id.clone();
            let mut session_history: HashMap<u32, Vec<Message>> = HashMap::new();
            let mut prev_session: u32 = 0;

            for (turn_idx, turn) in task.turns.iter().enumerate() {
                let turn_start = Instant::now();
                self.active_turn_index = turn_idx;
                harness.turn_begin(&task.id, turn_idx);

                // ── SESSION BOUNDARY DETECTION ──
                // When session changes, summarize the previous session and store as belief
                if turn.session != prev_session && prev_session > 0 {
                    if let Some(history) = session_history.get(&prev_session) {
                        let summary = self.summarize_session(history);
                        let keywords = self.extract_keywords(history);

                        self.session_summaries
                            .entry(task.id.clone())
                            .or_default()
                            .push(SessionSummary {
                                project_notes: engineering_notes(history),
                                task_id: task.id.clone(),
                                session: prev_session,
                                summary: summary.clone(),
                                key_decisions: keywords.clone(),
                                keywords: keywords.clone(),
                            });

                        // Store as persistent belief
                        self.push_belief(PushBeliefArgs {
                            content: summary.clone(),
                            confidence: 0.9,
                            domain: turn.domain.clone(),
                            source_task: task.id.clone(),
                            source_turn: turn_idx,
                            keywords: keywords.clone(),
                            source_excerpt: Some(truncate(&summary, 280).to_string()),
                            supporting_evidence: vec![format!(
                                "session={} summary boundary at turn {}",
                                prev_session, turn_idx
                            )],
                            human_committed: false,
                        });
                    }
                }
                prev_session = turn.session;

                let session_compaction_applied = {
                    let h = session_history.entry(turn.session).or_default();
                    self.maybe_compact_session_history(h, turn.session)
                };
                let session_history_len = session_history
                    .get(&turn.session)
                    .map(|x| x.len())
                    .unwrap_or(0);

                // ── CONTEXT RANKING ──
                self.prepare_retrieval_embeddings().await;
                let expanded = self.expand_temporal_query(&turn.user);
                let q_emb = if hsm_embed_beliefs_enabled()
                    && self.embedding_index.len() == self.beliefs.len()
                    && !self.beliefs.is_empty()
                {
                    match self.embed_query(&expanded).await {
                        Ok(v) => Some(v),
                        Err(e) => {
                            tracing::warn!(target: "hsm", "embed_query failed: {e}");
                            None
                        }
                    }
                } else {
                    None
                };
                let engineering =
                    task.domain == "software_engineering" && turn.expected_tool.is_none();
                let ctx = self.build_ranked_context(
                    &expanded,
                    &task.domain,
                    turn.requires_recall,
                    &task.id,
                    q_emb.as_deref(),
                    engineering.then_some(turn.session),
                );

                // ── REPUTATION-BASED SKILL SELECTION ──
                let best_skill = self.select_skill(&task.domain, turn.domain.as_deref());

                if self.collect_traces {
                    self.traces.push(HsmTurnTrace {
                        task_id: task.id.clone(),
                        turn_index: turn_idx,
                        session: turn.session,
                        requires_recall: turn.requires_recall,
                        selected_skill_id: best_skill.as_ref().map(|s| s.id.clone()),
                        selected_skill_domain: best_skill.as_ref().map(|s| s.domain.clone()),
                        belief_ranks: ctx.belief_ranks.clone(),
                        session_summaries_injected: ctx.session_summary_sessions.clone(),
                        injected_char_len: ctx.injected_text.len(),
                        injected_preview: ctx.injected_text.chars().take(800).collect::<String>(),
                        session_compaction_applied,
                        session_history_len,
                    });
                }

                // ── BUILD AUGMENTED PROMPT ──
                let mut messages = Vec::new();

                // System prompt with skill guidance
                let mut system = if engineering {
                    "You are a senior engineer. Answer the current request directly in the requested format. Distinguish confirmed decisions from suggestions. Lead with the answer and keep explanations under 150 words unless more detail is requested. For code or specifications give the smallest complete working artifact, using compact syntax and shared definitions. Omit optional features, repeated examples and surrounding prose.".to_string()
                } else {
                    self.system_prompt.clone()
                };
                if let Some(skill) = &best_skill {
                    if engineering {
                        system.push_str(&format!("\nExpertise: {}.", skill.description));
                    } else {
                        system.push_str(&format!(
                            "\n\nYour expertise area: {}. Apply this knowledge.",
                            skill.description
                        ));
                    }
                }
                messages.push(Message::system(&system));

                // Inject persistent memory context (cross-session recall).
                // Keep this as a user message (not a second system message) for broad provider compatibility.
                if !engineering && !ctx.injected_text.is_empty() {
                    let context_block = format!(
                        "## Relevant context from previous sessions:\n{}",
                        ctx.injected_text
                    );
                    messages.push(Message::user(&context_block));
                }

                // Add within-session history
                messages.extend(
                    session_history
                        .get(&turn.session)
                        .into_iter()
                        .flatten()
                        .cloned(),
                );

                // Keep notes at user priority and distinguish the active request.
                if engineering && !ctx.injected_text.is_empty() {
                    let guidance = match best_skill.as_ref().map(|skill| skill.id.as_str()) {
                        Some("debugging" | "architecture") => {
                            "First summarize the original problem in one sentence using the user's own terminology for the project, stack, numbers, errors, settings and options. Explain what has changed and why. For specifications put the context in the description."
                        }
                        _ => {
                            "Briefly restate the relevant requirements in the user's terms, including the stack, scale, constraints and earlier trade-offs. Explain what changes and what stays. For specifications, express these requirements directly in the artifact."
                        }
                    };
                    messages.push(Message::user(format!(
                        "Previous session (background only): {}\n{guidance}\nCurrent request: {}",
                        ctx.injected_text, turn.user
                    )));
                } else {
                    messages.push(Message::user(&turn.user));
                }

                // ── LLM CALL ──
                let (response_text, prompt_tokens, completion_tokens, error) =
                    self.call_llm(&messages).await;
                let latency_ms = turn_start.elapsed().as_millis() as u64;
                harness.turn_end(&task.id, turn_idx, turn_start, error.as_deref());

                let tm = finalize_turn_metrics(
                    &self.client,
                    &self.model,
                    FinalizeTurnParams {
                        task_id: task.id.clone(),
                        turn_idx,
                        turn,
                        response: response_text,
                        latency_ms,
                        prompt_tokens,
                        completion_tokens,
                        error,
                        injected_memory_context: &ctx.injected_text,
                    },
                )
                .await;

                // Update skill reputation
                if let Some(skill) = &best_skill {
                    self.update_skill_reputation(&skill.id, tm.keyword_score);
                }

                // Extract and store new beliefs from this response
                if tm.keyword_score > self.cfg().store_belief_min_score {
                    let belief_text = format!(
                        "Q: {}\nA: {}",
                        truncate(&turn.user, 300),
                        truncate(&tm.response, 600)
                    );
                    self.push_belief(PushBeliefArgs {
                        keywords: self.extract_keywords_from_text(&belief_text, 4, 12),
                        content: belief_text,
                        confidence: tm.keyword_score,
                        domain: turn.domain.clone(),
                        source_task: task.id.clone(),
                        source_turn: turn_idx,
                        source_excerpt: Some(truncate(&tm.response, 280).to_string()),
                        supporting_evidence: vec![format!(
                            "question={}",
                            truncate(&turn.user, 180)
                        )],
                        human_committed: false,
                    });
                }

                let history = session_history.entry(turn.session).or_default();
                history.push(Message::user(&turn.user));
                history.push(Message::assistant(tm.response.clone()));
                metrics.turns.push(tm);
            }

            // End of task: summarize final session
            if let Some(history) = session_history.get(&prev_session) {
                let summary = self.summarize_session(history);
                let keywords = self.extract_keywords(history);
                self.session_summaries
                    .entry(task.id.clone())
                    .or_default()
                    .push(SessionSummary {
                        project_notes: engineering_notes(history),
                        task_id: task.id.clone(),
                        session: prev_session,
                        summary: summary.clone(),
                        key_decisions: keywords.clone(),
                        keywords,
                    });
                self.push_belief(PushBeliefArgs {
                    content: summary.clone(),
                    confidence: 0.85,
                    domain: Some(task.domain.clone()),
                    source_task: task.id.clone(),
                    source_turn: task.turns.len(),
                    keywords: Vec::new(),
                    source_excerpt: Some(truncate(&summary, 280).to_string()),
                    supporting_evidence: vec![format!(
                        "final session={} summary across {} messages",
                        prev_session,
                        history.len()
                    )],
                    human_committed: false,
                });
            }
        }

        metrics.total_duration_ms = run_start.elapsed().as_millis() as u64;
        metrics
    }

    /// Snip-style in-session compaction: summarize and drop older turns, insert a `<compact_boundary>` user turn.
    //
    // (`is_synthetic_compact_boundary` is a free function below so the drop
    // filter and its tests share one definition of the marker.)
    fn maybe_compact_session_history(&mut self, history: &mut Vec<Message>, session: u32) -> bool {
        let cfg = self.cfg();
        if !cfg.session_compaction_enabled {
            return false;
        }
        let trigger = cfg.session_compaction_trigger_messages;
        let keep = cfg.session_compaction_keep_tail_messages;
        let Some(prefix) = snip_session_prefix(history, trigger, keep) else {
            return false;
        };
        // Record the exact dropped spans: divergence analysis in the paired
        // collector needs what the compacted run lost, not just that it lost.
        //
        // Synthetic boundaries are excluded (08o5.6): a `<compact_boundary>` we
        // inserted ourselves is our own summary, not evidence the run lost, and
        // later snips re-drain earlier boundaries — recording them would report
        // our own compaction output back to us as dropped context.
        let turn_index = self.active_turn_index;
        self.compaction_dropped
            .entry((self.active_task_id.clone(), session))
            .or_default()
            .extend(
                prefix
                    .iter()
                    .filter(|m| !is_synthetic_compact_boundary(&m.content))
                    .map(|m| DroppedSpan {
                        turn_index,
                        text: format!("{}: {}", m.role, m.content),
                    }),
            );
        let summary = self.summarize_session(&prefix);
        let body = memory_snippet_one_line(&summary, 4000);
        let boundary = format!(
            "<compact_boundary type=\"session_snip\" session={}>\nPrior in-session dialogue was summarized (older turns removed from the transcript):\n{}\n</compact_boundary>",
            session, body
        );
        history.insert(0, Message::user(boundary));
        true
    }

    /// Paired-run ACON collector (bead hsm-lcm-frontier-compaction-08o5.4):
    /// run the same tasks through a full-context runner and a compacted
    /// runner, then derive one `CompactionFailurePair` per turn where full
    /// context passed the keyword gate and the compacted run failed it.
    ///
    /// The two runners must be freshly constructed with identical configs
    /// except `session_compaction_enabled` — asserted here so a misconfigured
    /// pair cannot silently produce empty evidence.
    pub async fn run_compaction_pairs(
        full: &mut HsmRunner<P>,
        compacted: &mut HsmRunner<P>,
        tasks: &[EvalTask],
    ) -> (RunnerMetrics, RunnerMetrics, Vec<CompactionFailurePair>) {
        assert!(
            !full.cfg().session_compaction_enabled,
            "the full-context runner must have session compaction disabled"
        );
        assert!(
            compacted.cfg().session_compaction_enabled,
            "the compacted runner must have session compaction enabled"
        );
        let threshold = compacted.cfg().compaction_pair_divergence_threshold;
        let full_metrics = full.run(tasks).await;
        let compacted_metrics = compacted.run(tasks).await;
        let pairs = compaction_failure_pairs_from(
            tasks,
            &full_metrics,
            &compacted_metrics,
            &compacted.compaction_dropped,
            threshold,
        );
        (full_metrics, compacted_metrics, pairs)
    }

    /// Rank beliefs and session summaries; build injected context block + trace metadata.
    ///
    /// `expanded_query` should include [`Self::expand_temporal_query`] output when recall matters.
    /// When `query_embedding` is set and the index is populated, keyword order is fused with
    /// cosine neighbors via RRF ([`rrf_fuse_keyword_semantic`]).
    fn build_ranked_context(
        &self,
        expanded_query: &str,
        domain: &str,
        requires_recall: bool,
        task_id: &str,
        query_embedding: Option<&[f32]>,
        engineering_session: Option<u32>,
    ) -> RankedContextResult {
        if !requires_recall {
            return RankedContextResult::empty();
        }

        let r = self.cfg().resolve_memory(domain);
        if !r.inject {
            return RankedContextResult::empty();
        }

        let query_lower = expanded_query.to_lowercase();
        let query_words: Vec<&str> = query_lower.split_whitespace().collect();
        let now_unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        // The current session is already in the conversation. For engineering
        // replies use the ranked user notes once, without duplicating Q/A beliefs.
        let notes_only =
            engineering_session.is_some() && r.include_summaries && r.max_session_summaries > 0;
        let eligible = |i: usize| !notes_only && self.beliefs[i].source_task == task_id;
        let mut scored: Vec<(usize, f64)> = self
            .beliefs
            .iter()
            .enumerate()
            .filter(|(i, _)| eligible(*i))
            .map(|(i, belief)| {
                let mut score = 0.0;

                let belief_lower = belief.content.to_lowercase();
                let matching_words = query_words
                    .iter()
                    .filter(|w| w.len() > 3 && belief_lower.contains(**w))
                    .count();
                score += matching_words as f64 * self.cfg().query_overlap_weight;

                if belief.domain.as_deref() == Some(domain) {
                    score += self.cfg().domain_match_bonus;
                }

                if belief.source_task == task_id {
                    score += self.cfg().same_task_bonus;
                }

                if belief_lower.contains("session metadata:") {
                    score -= 0.35;
                }

                let kw_overlap = belief
                    .keywords
                    .iter()
                    .filter(|kw| query_lower.contains(&kw.to_lowercase()))
                    .count();
                score += kw_overlap as f64 * self.cfg().belief_keyword_overlap_weight;

                // LongMemEval-style recall benefits from user-authored dated facts.
                if belief_lower.contains(" user:") {
                    score += 0.45;
                } else if belief_lower.contains(" assistant:") {
                    score += 0.05;
                }
                let temporal_tokens = [
                    "january",
                    "february",
                    "march",
                    "april",
                    "may",
                    "june",
                    "july",
                    "august",
                    "september",
                    "october",
                    "november",
                    "december",
                    "before",
                    "after",
                    "first",
                    "last",
                    "earlier",
                    "later",
                    "week",
                    "weeks",
                    "month",
                    "months",
                    "day",
                    "days",
                    "sunday",
                    "monday",
                    "tuesday",
                    "wednesday",
                    "thursday",
                    "friday",
                    "saturday",
                ];
                let temporal_hits = temporal_tokens
                    .iter()
                    .filter(|tok| query_lower.contains(**tok) && belief_lower.contains(**tok))
                    .count();
                score += temporal_hits as f64 * 0.25;

                // Prefer recent beliefs and later turns in the originating task.
                let age_secs = now_unix.saturating_sub(belief.created_at);
                let recency = 1.0 / (1.0 + (age_secs as f64 / 3600.0));
                score += recency * 0.05;
                score += (belief.source_turn.min(20) as f64 / 20.0) * 0.03;

                score *= belief.confidence;

                (i, score)
            })
            .filter(|(_, s)| *s >= r.belief_threshold)
            .collect();

        scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

        let keyword_ranked = scored;

        let sem_pool = r.top_k.saturating_mul(4).max(32);
        let semantic_hits: Vec<(usize, f32)> = if let Some(qemb) = query_embedding.filter(|_| {
            self.embedding_index.len() == self.beliefs.len() && !self.beliefs.is_empty()
        }) {
            self.embedding_index
                .search(qemb, sem_pool)
                .into_iter()
                .filter(|(i, _)| eligible(*i))
                .collect()
        } else {
            Vec::new()
        };

        let fused: Vec<(usize, f64)> = if !semantic_hits.is_empty() {
            rrf_fuse_keyword_semantic(&keyword_ranked, &semantic_hits, RRF_K)
        } else {
            keyword_ranked.clone()
        };

        let mut belief_lines: Vec<String> = Vec::new();
        let mut belief_ranks: Vec<BeliefRankEntry> = Vec::new();
        let mut chosen: Vec<(usize, f64)> = Vec::new();
        let mut session_counts: HashMap<u32, usize> = HashMap::new();
        for (idx, score) in &fused {
            if chosen.len() >= r.top_k {
                break;
            }
            let belief = &self.beliefs[*idx];
            if let Some(session) = belief_session_number(&belief.content) {
                let cnt = session_counts.entry(session).or_insert(0);
                let allow = match r.max_beliefs_per_session {
                    None => true,
                    Some(max) => *cnt < max,
                };
                if allow {
                    *cnt += 1;
                    chosen.push((*idx, *score));
                }
            }
        }
        for (idx, score) in &fused {
            if chosen.len() >= r.top_k {
                break;
            }
            if chosen.iter().any(|(chosen_idx, _)| chosen_idx == idx) {
                continue;
            }
            let belief = &self.beliefs[*idx];
            if let Some(session) = belief_session_number(&belief.content) {
                let cnt = session_counts.entry(session).or_insert(0);
                let allow = match r.max_beliefs_per_session {
                    None => true,
                    Some(max) => *cnt < max,
                };
                if !allow {
                    continue;
                }
                *cnt += 1;
            }
            chosen.push((*idx, *score));
        }
        chosen.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

        for (idx, score) in chosen.iter() {
            let belief = &self.beliefs[*idx];
            let body = memory_snippet_one_line(&belief.content, r.max_belief_snippet);
            belief_ranks.push(BeliefRankEntry {
                belief_index: *idx,
                score: *score,
                source_task: belief.source_task.clone(),
                preview: body.clone(),
            });
            belief_lines.push(format!(
                "- [belief score={:.2} task={}] {}",
                *score, belief.source_task, body
            ));
        }

        let mut session_summary_sessions = Vec::new();
        let mut summary_lines: Vec<String> = Vec::new();

        if r.include_summaries {
            if let Some(summaries) = self.session_summaries.get(task_id) {
                let mut scored_summaries: Vec<(&SessionSummary, f64)> = summaries
                    .iter()
                    .filter(|s| s.task_id == task_id && Some(s.session) != engineering_session)
                    .map(|s| {
                        let mut score = if notes_only {
                            self.cfg().same_task_bonus
                        } else {
                            0.0
                        };
                        let summary_lower = s.summary.to_lowercase();
                        let matching_words = query_words
                            .iter()
                            .filter(|w| w.len() > 3 && summary_lower.contains(**w))
                            .count();
                        score += matching_words as f64 * self.cfg().query_overlap_weight;

                        let decision_hits = s
                            .key_decisions
                            .iter()
                            .filter(|d| query_lower.contains(&d.to_lowercase()))
                            .count();
                        score += decision_hits as f64 * 0.12;

                        let keyword_hits = s
                            .keywords
                            .iter()
                            .filter(|kw| query_lower.contains(&kw.to_lowercase()))
                            .count();
                        score += keyword_hits as f64 * 0.08;
                        (s, score)
                    })
                    .filter(|(_, sc)| *sc >= r.summary_threshold)
                    .collect();
                scored_summaries
                    .sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

                for (s, sc) in scored_summaries.into_iter().take(r.max_session_summaries) {
                    session_summary_sessions.push(s.session);
                    if notes_only {
                        summary_lines.push(memory_snippet_one_line(
                            &s.project_notes,
                            r.max_summary_snippet,
                        ));
                        continue;
                    }
                    let body = memory_snippet_one_line(&s.summary, r.max_summary_snippet);
                    summary_lines.push(format!(
                        "- [session={} score={:.2}] {}",
                        s.session, sc, body
                    ));
                }
            }
        }

        let mut context_parts = belief_lines;
        context_parts.extend(summary_lines);

        let joined = context_parts.join("\n");
        let after_budget = if joined.len() > r.char_budget {
            truncate(&joined, r.char_budget).to_string()
        } else {
            joined
        };
        let injected_text = truncate_entrypoint_content(
            &after_budget,
            self.cfg().memory_entrypoint_max_lines,
            self.cfg().memory_entrypoint_max_bytes,
        );

        RankedContextResult {
            injected_text,
            belief_ranks,
            session_summary_sessions,
        }
    }

    /// Select the best skill based on domain + reputation
    fn select_skill(&self, domain: &str, hint: Option<&str>) -> Option<TrackedSkill> {
        if let Some(hint) = hint {
            let id = hint.replace('_', "-");
            if let Some(skill) = self
                .skills
                .iter()
                .find(|s| s.domain == domain && s.id == id)
            {
                return Some(skill.clone());
            }
            // A different specialist in the same field is a poor fallback.
            if domain == "software_engineering" {
                return None;
            }
        }
        let mut candidates: Vec<&TrackedSkill> = self
            .skills
            .iter()
            .filter(|s| s.domain == domain || domain == "stress_test")
            .collect();

        if candidates.is_empty() {
            return None;
        }

        // Sort by reputation score: weighted combination of usage and success rate
        candidates.sort_by(|a, b| {
            let score_a = if a.usage_count > 0 {
                a.avg_keyword_score * 0.7 + (a.success_count as f64 / a.usage_count as f64) * 0.3
            } else {
                0.5 // neutral score for unused skills
            };
            let score_b = if b.usage_count > 0 {
                b.avg_keyword_score * 0.7 + (b.success_count as f64 / b.usage_count as f64) * 0.3
            } else {
                0.5
            };
            score_b
                .partial_cmp(&score_a)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        candidates.first().cloned().cloned()
    }

    /// Update skill reputation after a turn
    fn update_skill_reputation(&mut self, skill_id: &str, keyword_score: f64) {
        let thr = self.cfg().skill_success_threshold;
        let alpha = self.cfg().skill_reputation_alpha;
        if let Some(skill) = self.skills.iter_mut().find(|s| s.id == skill_id) {
            skill.usage_count += 1;
            if keyword_score >= thr {
                skill.success_count += 1;
            }
            skill.avg_keyword_score =
                alpha * keyword_score + (1.0 - alpha) * skill.avg_keyword_score;
        }
    }

    /// Summarize a session's conversation history (without LLM, for speed)
    fn summarize_session(&self, history: &[Message]) -> String {
        let mut summary_parts = Vec::new();
        for msg in history {
            if msg.role == "user" {
                summary_parts.push(format!("User asked: {}", truncate(&msg.content, 150)));
            } else if msg.role == "assistant" {
                summary_parts.push(format!("Discussed: {}", truncate(&msg.content, 200)));
            }
        }
        summary_parts.join(" | ")
    }

    /// Extract keywords from conversation history
    fn extract_keywords(&self, history: &[Message]) -> Vec<String> {
        let all_text: String = history
            .iter()
            .map(|m| m.content.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        let lower = all_text.to_lowercase();
        let candidates = self.extract_keywords_from_text(&lower, 5, 32);
        let mut word_counts: HashMap<String, usize> = HashMap::new();
        for word in lower.split(|c: char| !c.is_alphanumeric()) {
            if word.len() > 4 {
                *word_counts.entry(word.to_string()).or_insert(0) += 1;
            }
        }
        candidates
            .into_iter()
            .filter(|kw| word_counts.get(kw).copied().unwrap_or(0) >= 2)
            .take(10)
            .collect()
    }

    async fn call_llm(&mut self, messages: &[Message]) -> (String, usize, usize, Option<String>) {
        let request = LlmRequest {
            model: self.model.clone(),
            messages: messages.to_vec(),
            temperature: self.cfg().llm_temperature,
            max_tokens: Some(self.cfg().llm_max_tokens),
            ..LlmRequest::default()
        };

        let call = self.runtime.call(request).await;
        (
            call.response,
            call.prompt_tokens,
            call.completion_tokens,
            call.error,
        )
    }
}

/// Claude Code `memdir` / `MEMORY.md` caps: line count first, then byte cap at a newline (UTF-8 safe).
fn truncate_entrypoint_content(raw: &str, max_lines: usize, max_bytes: usize) -> String {
    const ENTRYPOINT_NAME: &str = "injected memory block";
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let content_lines: Vec<&str> = trimmed.lines().collect();
    let line_count = content_lines.len();
    let byte_count = trimmed.len();

    let was_line_truncated = line_count > max_lines;
    let was_byte_truncated = byte_count > max_bytes;

    if !was_line_truncated && !was_byte_truncated {
        return trimmed.to_string();
    }

    let mut truncated = if was_line_truncated {
        content_lines[..max_lines].join("\n")
    } else {
        trimmed.to_string()
    };

    if truncated.len() > max_bytes {
        let mut cut = max_bytes.min(truncated.len());
        while cut > 0 && !truncated.is_char_boundary(cut) {
            cut -= 1;
        }
        if let Some(pos) = truncated[..cut].rfind('\n') {
            truncated.truncate(if pos > 0 { pos } else { cut });
        } else {
            truncated.truncate(cut);
        }
    }

    let reason = if was_byte_truncated && !was_line_truncated {
        format!(
            "{} bytes (limit: {max_bytes}) — entries are too long",
            byte_count
        )
    } else if was_line_truncated && !was_byte_truncated {
        format!("{line_count} lines (limit: {max_lines})")
    } else {
        format!("{line_count} lines and {byte_count} bytes")
    };

    format!(
        "{truncated}\n\n> WARNING: {ENTRYPOINT_NAME} is {reason}. Only part was loaded. Keep injection lines short; move detail into retrieval.",
    )
}

/// Flatten multi-line belief/summary text into one short line for prompt injection.
fn memory_snippet_one_line(s: &str, max_chars: usize) -> String {
    let collapsed: String = s
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let flat: String = collapsed.split_whitespace().collect::<Vec<_>>().join(" ");
    flat.chars().take(max_chars).collect()
}

/// Truncate a string to max_len characters
fn truncate(s: &str, max_len: usize) -> &str {
    if s.len() <= max_len {
        s
    } else {
        let boundary = s
            .char_indices()
            .take_while(|(i, _)| *i < max_len)
            .last()
            .map(|(i, c)| i + c.len_utf8())
            .unwrap_or(max_len);
        &s[..boundary]
    }
}

/// Bounds-checked session snip: drains the prefix that compaction removes,
/// or `None` when the history is below the trigger or the tail bounds are
/// degenerate. Pure so the paired-run collector's drop semantics are
/// testable without a model.
fn snip_session_prefix(
    history: &mut Vec<Message>,
    trigger: usize,
    keep: usize,
) -> Option<Vec<Message>> {
    if history.len() <= trigger {
        return None;
    }
    if keep == 0 || keep >= history.len() {
        return None;
    }
    let split = history.len() - keep;
    Some(history.drain(..split).collect())
}

// `CompactionFailurePair` and `write_compaction_failure_pairs` are owned by
// the Company OS ledger (`company_os::compaction_evidence`): the evidence is
// consumed by the compaction_guideline surface, so the spine defines the
// vocabulary and this eval runner produces into it.
pub use crate::company_os::compaction_evidence::{
    write_compaction_failure_pairs, CompactionFailurePair,
};

/// True for a `<compact_boundary …>` message this runner inserted itself.
///
/// Matched on the opening tag rather than an exact string because the tag
/// carries a session attribute, and on the prefix after trimming because the
/// boundary is always the whole message.
pub fn is_synthetic_compact_boundary(content: &str) -> bool {
    content.trim_start().starts_with("<compact_boundary")
}

/// Derive divergences from two completed passes. Pure: metrics in, pairs out.
pub fn compaction_failure_pairs_from(
    tasks: &[EvalTask],
    full: &RunnerMetrics,
    compacted: &RunnerMetrics,
    dropped: &HashMap<(String, u32), Vec<DroppedSpan>>,
    divergence_threshold: f64,
) -> Vec<CompactionFailurePair> {
    /// One side's per-turn outcome. `error` is carried because a turn that
    /// errored says nothing about compaction (08o5.6).
    struct Outcome {
        keyword_score: f64,
        response: String,
        error: Option<String>,
    }
    // Collecting straight into a map would let a duplicate (task_id, turn_index)
    // silently overwrite its predecessor and quietly change which response the
    // pair is derived from. Detect instead: duplicates mean the metrics are
    // malformed, and dropping those keys is safer than picking a winner.
    let index = |metrics: &RunnerMetrics| -> HashMap<(String, usize), Outcome> {
        let mut out: HashMap<(String, usize), Outcome> = HashMap::new();
        let mut duplicated: Vec<(String, usize)> = Vec::new();
        for t in &metrics.turns {
            let key = (t.task_id.clone(), t.turn_index);
            if out.contains_key(&key) {
                duplicated.push(key);
                continue;
            }
            out.insert(
                key,
                Outcome {
                    keyword_score: t.keyword_score,
                    response: t.response.clone(),
                    error: t.error.clone(),
                },
            );
        }
        for key in duplicated {
            tracing::warn!(
                target: "eval.compaction_pairs",
                task_id = %key.0,
                turn_index = key.1,
                "duplicate turn metrics for one key; excluding it from divergence analysis"
            );
            out.remove(&key);
        }
        out
    };
    let full_by_key = index(full);
    let compacted_by_key = index(compacted);

    let mut pairs = Vec::new();
    for task in tasks {
        for (turn_idx, turn) in task.turns.iter().enumerate() {
            let key = (task.id.clone(), turn_idx);
            let (Some(full_turn), Some(compacted_turn)) =
                (full_by_key.get(&key), compacted_by_key.get(&key))
            else {
                continue;
            };
            // A provider or LLM failure on either side is not evidence that
            // compaction lost context; attributing it to compaction would teach
            // the guideline surface from an unrelated outage (08o5.6).
            if full_turn.error.is_some() || compacted_turn.error.is_some() {
                continue;
            }
            let (full_score, compacted_score) =
                (full_turn.keyword_score, compacted_turn.keyword_score);
            let compacted_response = &compacted_turn.response;
            if full_score < divergence_threshold || compacted_score >= divergence_threshold {
                continue;
            }
            let compacted_lower = compacted_response.to_lowercase();
            let full_lower = full_turn.response.to_lowercase();
            // Differential, not absolute: a keyword the FULL run also missed was
            // never something compaction took away, so counting it would credit
            // compaction with a loss it did not cause (08o5.6).
            let missed_keywords: Vec<String> = turn
                .expected_keywords
                .iter()
                .filter(|k| {
                    let needle = k.to_lowercase();
                    !compacted_lower.contains(&needle) && full_lower.contains(&needle)
                })
                .cloned()
                .collect();
            // Only spans dropped at or before the failing turn. Drops accumulate
            // over a session, so the unfiltered set includes spans removed AFTER
            // this turn — evidence that did not exist when it failed (08o5.6).
            let dropped_spans: Vec<String> = dropped
                .get(&(task.id.clone(), turn.session))
                .map(|spans| {
                    spans
                        .iter()
                        .filter(|span| span.turn_index <= turn_idx)
                        .map(|span| span.text.clone())
                        .collect()
                })
                .unwrap_or_default();
            let needed_spans: Vec<String> = dropped_spans
                .iter()
                .filter(|span| {
                    let span_lower = span.to_lowercase();
                    missed_keywords
                        .iter()
                        .any(|k| span_lower.contains(&k.to_lowercase()))
                })
                .cloned()
                .collect();
            pairs.push(CompactionFailurePair {
                task_id: task.id.clone(),
                turn_index: turn_idx,
                session: turn.session,
                failing_step: turn.user.clone(),
                expected_keywords: turn.expected_keywords.clone(),
                missed_keywords,
                full_score,
                compacted_score,
                compacted_response: truncate(compacted_response, 600).to_string(),
                dropped_spans,
                needed_spans,
            });
        }
    }
    pairs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engineering_recall_keeps_user_constraints_and_scopes_history() {
        let mut runner = HsmRunner::new(LlmClient::new().unwrap());
        let domain = "software_engineering";
        runner.ingest_session_history(
            "other",
            domain,
            1,
            &[Message::user("Use AlienAPI for storage")],
        );
        runner.ingest_session_history(
            "project",
            domain,
            1,
            &[
                Message::user("Design a REST service for accounts and projects."),
                Message::user("Limit to 30 clients."),
                Message::assistant("Example using AlienAPI"),
            ],
        );
        let current =
            runner.build_ranked_context("storage", domain, true, "project", None, Some(1));
        assert!(current.injected_text.is_empty());
        let recall = runner.build_ranked_context("storage", domain, true, "project", None, Some(2));
        assert_eq!(
            recall.injected_text,
            "Design a REST service for accounts and projects. Limit to 30 clients."
        );
        assert_eq!(recall.session_summary_sessions, vec![1]);
        assert!(runner.select_skill(domain, Some("refactoring")).is_none());
        let generic = runner.build_ranked_context("storage", domain, true, "project", None, None);
        assert!(!generic.belief_ranks.is_empty());
        assert!(generic
            .belief_ranks
            .iter()
            .all(|b| b.source_task == "project"));
        assert_eq!(
            runner.select_skill(domain, Some("debugging")).unwrap().id,
            "debugging"
        );
        assert_eq!(
            runner.select_skill(domain, Some("api_design")).unwrap().id,
            "api-design"
        );
    }

    #[test]
    fn resolve_memory_tightens_se_ds() {
        let cfg = HsmRunnerConfig::default();
        let r = cfg.resolve_memory("software_engineering");
        assert!(r.char_budget < cfg.context_char_budget);
        assert!(r.top_k <= cfg.context_top_k);
        assert!(r.belief_threshold >= cfg.context_score_threshold);
        assert_eq!(r.max_beliefs_per_session, Some(1));

        let ds = cfg.resolve_memory("data_science");
        assert_eq!(ds.char_budget, r.char_budget);

        let biz = cfg.resolve_memory("business");
        assert_eq!(biz.char_budget, cfg.context_char_budget);
        assert_eq!(biz.top_k, cfg.context_top_k);
        assert_eq!(biz.max_beliefs_per_session, Some(1));
    }

    #[test]
    fn resolve_memory_longmemeval_wide_retrieval() {
        let cfg = HsmRunnerConfig::default();
        let r = cfg.resolve_memory("longmemeval");
        assert_eq!(r.top_k, 15);
        assert_eq!(r.char_budget, 8000);
        assert_eq!(r.max_beliefs_per_session, Some(15));
        assert!((r.belief_threshold - 0.04).abs() < 1e-9);
    }

    #[test]
    fn rrf_fuse_combines_ranks() {
        let kw = vec![(0usize, 1.0f64), (2usize, 0.5)];
        let sem = vec![(1usize, 0.9f32), (0usize, 0.8f32)];
        let fused = rrf_fuse_keyword_semantic(&kw, &sem, 60.0);
        assert!(fused.len() >= 2);
        assert!(fused.iter().any(|(i, _)| *i == 0));
    }

    #[test]
    fn memory_snippet_flattens() {
        let s = "line one\n\nline two  \t multi";
        let o = memory_snippet_one_line(s, 100);
        assert!(!o.contains('\n'));
        assert!(o.contains("line one"));
    }

    #[test]
    fn entrypoint_line_cap_appends_warning() {
        let lines: String = (0..5)
            .map(|i| format!("L{i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let out = truncate_entrypoint_content(&lines, 3, 100_000);
        assert!(out.contains("WARNING"));
        assert!(out.starts_with("L0\nL1\nL2"));
        assert!(!out.contains("L4"));
    }

    #[test]
    fn entrypoint_byte_cap_truncates_long_lines() {
        let s = "x".repeat(400);
        let out = truncate_entrypoint_content(&s, 10_000, 80);
        assert!(out.contains("WARNING"));
        assert!(out.len() < s.len());
    }

    #[test]
    fn ingest_history_exports_provenance_and_revision_links() {
        let client =
            LlmClient::new().expect("llm client should construct with default provider set");
        let mut runner = HsmRunner::with_config(client, HsmRunnerConfig::default());
        let history = vec![
            Message::user("Deploy to staging first and use cookie sessions for auth."),
            Message::assistant("Understood. I will use cookie sessions."),
            Message::user(
                "Correction: use JWT auth instead of cookie sessions, and deploy to production after staging.",
            ),
        ];

        runner.ingest_session_history("task-1", "software_engineering", 1, &history);

        let snapshot = runner.export_memory_snapshot();
        assert!(snapshot.beliefs.iter().any(|b| b
            .source_excerpt
            .as_deref()
            .unwrap_or_default()
            .contains("cookie sessions")));
        assert!(snapshot
            .beliefs
            .iter()
            .any(|b| !b.supporting_evidence.is_empty()));
        assert!(snapshot
            .beliefs
            .iter()
            .any(|b| b.human_committed && b.source_excerpt.is_some()));
        assert!(snapshot
            .beliefs
            .iter()
            .any(|b| b.supersedes_belief_index.is_some() || !b.contradicting_evidence.is_empty()));
        assert!(snapshot.beliefs.iter().any(|b| b
            .claims
            .iter()
            .any(|claim| claim.relation == "auth_method" && claim.object == "jwt")));
        assert!(snapshot
            .beliefs
            .iter()
            .any(|b| b.claims.iter().any(|claim| {
                claim.relation == "deploy_target"
                    && claim.object == "production"
                    && claim.temporal_hint.as_deref() == Some("after_staging")
            })));
    }
}

#[cfg(test)]
mod compaction_pair_tests {
    use super::*;

    fn turn(user: &str, keywords: &[&str], session: u32) -> crate::eval::tasks::Turn {
        crate::eval::tasks::Turn {
            user: user.to_string(),
            expected_keywords: keywords.iter().map(|s| s.to_string()).collect(),
            session,
            requires_recall: true,
            domain: None,
            expected_tool: None,
            expected_arg_keys: Vec::new(),
        }
    }

    fn task(id: &str, turns: Vec<crate::eval::tasks::Turn>) -> EvalTask {
        EvalTask {
            id: id.to_string(),
            name: id.to_string(),
            domain: "longmemeval".to_string(),
            difficulty: 0.5,
            turns,
            tests: Vec::new(),
        }
    }

    fn turn_metric(task_id: &str, turn_index: usize, score: f64, response: &str) -> TurnMetrics {
        turn_metric_with_error(task_id, turn_index, score, response, None)
    }

    fn turn_metric_with_error(
        task_id: &str,
        turn_index: usize,
        score: f64,
        response: &str,
        error: Option<&str>,
    ) -> TurnMetrics {
        serde_json::from_value(serde_json::json!({
            "task_id": task_id,
            "turn_index": turn_index,
            "session": 1,
            "requires_recall": true,
            "response": response,
            "latency_ms": 0,
            "prompt_tokens": 0,
            "completion_tokens": 0,
            "keyword_score": score,
            "llm_calls": 1,
            "error": error,
        }))
        .expect("turn metric literal")
    }

    /// Dropped spans all attributed to turn 0 unless a test needs ordering.
    fn spans(texts: &[&str]) -> Vec<DroppedSpan> {
        texts
            .iter()
            .map(|text| DroppedSpan {
                turn_index: 0,
                text: (*text).to_string(),
            })
            .collect()
    }

    fn metrics(turns: Vec<TurnMetrics>) -> RunnerMetrics {
        let mut m = RunnerMetrics::new("test");
        m.turns = turns;
        m
    }

    #[test]
    fn snip_session_prefix_bounds() {
        let mut history: Vec<Message> = (0..6).map(|i| Message::user(format!("m{i}"))).collect();
        // Below trigger: untouched.
        assert!(snip_session_prefix(&mut history, 6, 2).is_none());
        assert_eq!(history.len(), 6);
        // Degenerate keep bounds: untouched.
        assert!(snip_session_prefix(&mut history, 4, 0).is_none());
        assert!(snip_session_prefix(&mut history, 4, 6).is_none());
        assert_eq!(history.len(), 6);
        // Real snip drains exactly len - keep, oldest first.
        let prefix = snip_session_prefix(&mut history, 4, 2).expect("snip");
        assert_eq!(prefix.len(), 4);
        assert_eq!(history.len(), 2);
        assert_eq!(prefix[0].content, "m0");
        assert_eq!(history[0].content, "m4");
    }

    #[test]
    fn divergence_yields_pair_with_needed_spans() {
        let tasks = vec![task(
            "t1",
            vec![turn("which database did we choose?", &["postgres"], 1)],
        )];
        let full = metrics(vec![turn_metric("t1", 0, 1.0, "we chose postgres")]);
        let compacted = metrics(vec![turn_metric("t1", 0, 0.0, "not sure")]);
        let mut dropped = HashMap::new();
        dropped.insert(
            ("t1".to_string(), 1u32),
            spans(&[
                "assistant: after review we chose Postgres for the ledger",
                "user: unrelated smalltalk",
            ]),
        );
        let pairs = compaction_failure_pairs_from(&tasks, &full, &compacted, &dropped, 0.5);
        assert_eq!(pairs.len(), 1);
        let pair = &pairs[0];
        assert_eq!(pair.task_id, "t1");
        assert_eq!(pair.missed_keywords, vec!["postgres".to_string()]);
        assert_eq!(pair.dropped_spans.len(), 2);
        assert_eq!(
            pair.needed_spans,
            vec!["assistant: after review we chose Postgres for the ledger".to_string()],
            "only the span carrying the missed evidence is 'needed'"
        );
    }

    // ── 08o5.6: attribution correctness ──────────────────────────────────
    // Each of these asserts that a pair is NOT manufactured from evidence the
    // compaction did not actually cause. A false pair is worse than a missing
    // one here: it becomes a derived guideline rule the system then trusts.

    #[test]
    fn a_turn_that_errored_on_either_side_is_not_compaction_evidence() {
        let tasks = vec![task("t1", vec![turn("q", &["postgres"], 1)])];
        let mut dropped = HashMap::new();
        dropped.insert(("t1".to_string(), 1u32), spans(&["assistant: postgres"]));

        // The compacted run failed because the provider errored, not because
        // context was lost.
        let full = metrics(vec![turn_metric("t1", 0, 1.0, "we chose postgres")]);
        let errored = metrics(vec![turn_metric_with_error(
            "t1",
            0,
            0.0,
            "",
            Some("provider 503"),
        )]);
        assert!(
            compaction_failure_pairs_from(&tasks, &full, &errored, &dropped, 0.5).is_empty(),
            "a provider failure in the compacted run is not a compaction loss"
        );

        // Symmetrically, an errored full run cannot establish the baseline.
        let full_errored = metrics(vec![turn_metric_with_error(
            "t1",
            0,
            1.0,
            "we chose postgres",
            Some("provider 503"),
        )]);
        let compacted = metrics(vec![turn_metric("t1", 0, 0.0, "not sure")]);
        assert!(
            compaction_failure_pairs_from(&tasks, &full_errored, &compacted, &dropped, 0.5)
                .is_empty(),
            "an errored full run cannot establish that context was sufficient"
        );
    }

    #[test]
    fn spans_dropped_after_the_failing_turn_are_not_cited() {
        let tasks = vec![task(
            "t1",
            vec![
                turn("first", &["postgres"], 1),
                turn("second", &["redis"], 1),
            ],
        )];
        let full = metrics(vec![
            turn_metric("t1", 0, 1.0, "postgres"),
            turn_metric("t1", 1, 1.0, "redis"),
        ]);
        let compacted = metrics(vec![
            turn_metric("t1", 0, 0.0, "unsure"),
            turn_metric("t1", 1, 0.0, "unsure"),
        ]);
        let mut dropped = HashMap::new();
        dropped.insert(
            ("t1".to_string(), 1u32),
            vec![
                DroppedSpan {
                    turn_index: 0,
                    text: "assistant: we picked postgres".to_string(),
                },
                // Dropped while turn 1 ran — it did not exist when turn 0 failed.
                DroppedSpan {
                    turn_index: 1,
                    text: "assistant: we also picked redis".to_string(),
                },
            ],
        );
        let pairs = compaction_failure_pairs_from(&tasks, &full, &compacted, &dropped, 0.5);
        assert_eq!(pairs.len(), 2);
        let first = pairs.iter().find(|p| p.turn_index == 0).expect("turn 0");
        assert_eq!(
            first.dropped_spans.len(),
            1,
            "turn 0 must not cite a span dropped during turn 1: {:?}",
            first.dropped_spans
        );
        assert!(first.needed_spans.iter().all(|s| !s.contains("redis")));
        let second = pairs.iter().find(|p| p.turn_index == 1).expect("turn 1");
        assert_eq!(second.dropped_spans.len(), 2, "turn 1 sees both");
    }

    #[test]
    fn a_keyword_the_full_run_also_missed_is_not_a_compaction_loss() {
        let tasks = vec![task("t1", vec![turn("q", &["postgres", "kafka"], 1)])];
        // The full run never said "kafka" either, so only "postgres" was lost.
        let full = metrics(vec![turn_metric("t1", 0, 1.0, "we chose postgres")]);
        let compacted = metrics(vec![turn_metric("t1", 0, 0.0, "not sure")]);
        let mut dropped = HashMap::new();
        dropped.insert(
            ("t1".to_string(), 1u32),
            spans(&["assistant: postgres and kafka were discussed"]),
        );
        let pairs = compaction_failure_pairs_from(&tasks, &full, &compacted, &dropped, 0.5);
        assert_eq!(
            pairs[0].missed_keywords,
            vec!["postgres".to_string()],
            "kafka was absent from the full run too, so compaction did not lose it"
        );
    }

    #[test]
    fn duplicate_turn_keys_are_excluded_rather_than_silently_collapsed() {
        let tasks = vec![task("t1", vec![turn("q", &["postgres"], 1)])];
        // Two metrics for the same (task, turn): malformed input. Picking one
        // would silently decide which response the pair is derived from.
        let full = metrics(vec![
            turn_metric("t1", 0, 1.0, "we chose postgres"),
            turn_metric("t1", 0, 1.0, "a different response"),
        ]);
        let compacted = metrics(vec![turn_metric("t1", 0, 0.0, "not sure")]);
        let dropped = HashMap::new();
        assert!(
            compaction_failure_pairs_from(&tasks, &full, &compacted, &dropped, 0.5).is_empty(),
            "a duplicated key must not yield a pair derived from an arbitrary winner"
        );
    }

    #[test]
    fn synthetic_compact_boundaries_are_not_dropped_evidence() {
        assert!(is_synthetic_compact_boundary(
            "<compact_boundary type=\"session_snip\" session=1>\nsummary\n</compact_boundary>"
        ));
        assert!(is_synthetic_compact_boundary(
            "  <compact_boundary session=2>x</compact_boundary>"
        ));
        assert!(
            !is_synthetic_compact_boundary("assistant: we chose postgres"),
            "real transcript content must still count as dropped evidence"
        );
    }

    #[test]
    fn no_pair_without_divergence() {
        let tasks = vec![task("t1", vec![turn("q", &["postgres"], 1)])];
        let both_pass = metrics(vec![turn_metric("t1", 0, 1.0, "postgres")]);
        let both_fail = metrics(vec![turn_metric("t1", 0, 0.0, "unsure")]);
        let dropped = HashMap::new();
        // Full and compacted both pass: no evidence.
        assert!(
            compaction_failure_pairs_from(&tasks, &both_pass, &both_pass, &dropped, 0.5).is_empty()
        );
        // Both fail: the loss is not attributable to compaction.
        assert!(
            compaction_failure_pairs_from(&tasks, &both_fail, &both_fail, &dropped, 0.5).is_empty()
        );
        // Compacted better than full (noise): not a compaction failure.
        assert!(
            compaction_failure_pairs_from(&tasks, &both_fail, &both_pass, &dropped, 0.5).is_empty()
        );
    }

    #[test]
    fn artifact_writer_round_trips() {
        let dir = std::env::temp_dir().join("hsm-compaction-pair-test");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pairs.json");
        let pairs = vec![CompactionFailurePair {
            task_id: "t1".into(),
            turn_index: 0,
            session: 1,
            failing_step: "q".into(),
            expected_keywords: vec!["postgres".into()],
            missed_keywords: vec!["postgres".into()],
            full_score: 1.0,
            compacted_score: 0.0,
            compacted_response: "unsure".into(),
            dropped_spans: vec!["assistant: postgres".into()],
            needed_spans: vec!["assistant: postgres".into()],
        }];
        write_compaction_failure_pairs(&path, &pairs).unwrap();
        let read: Vec<CompactionFailurePair> =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].needed_spans, pairs[0].needed_spans);
        let _ = std::fs::remove_file(&path);
    }
}
