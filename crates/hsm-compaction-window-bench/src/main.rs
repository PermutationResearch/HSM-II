//! LongMemEval compaction-window bench.
//!
//! Question: when a long chat history must be compacted, does a verbatim
//! sliding window plus pinned sinks (and receipted eviction) preserve the
//! evidence a later question needs better than summary compaction, at what
//! token cost, and how does that change with window size? The literature
//! prompt is arXiv:2608.28444 ("Sliding-window beats linear attention"):
//! a fixed-size compressed state loses what a later retrieval needs; a
//! verbatim window with a few never-evicted sinks does not.
//!
//! Method (deterministic, no LLM calls): every LongMemEval oracle question
//! is replayed as a transcript through the real `hsm-agent-context`
//! manager and deferred-compaction lane — its evidence sessions plus
//! distractor sessions pooled from other questions, in a seeded order, then
//! the question. Compaction is driven at every session boundary exactly as
//! the transport executor drives it (hard threshold → forced install). Each
//! arm is scored by how much of the answer-session text survives verbatim
//! in the final model-visible context, whether the answer's content words
//! are still present, and the final token estimate.
//!
//! Evidence doc: `docs/company-os/evidence/COMPACTION_WINDOW_BENCHMARK.md`.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;

use anyhow::Context;
use clap::{Parser, ValueEnum};
use serde::{Deserialize, Serialize};

use hsm_agent_context::semantic_quality::{inventory_markers, session_metadata_line};
use hsm_agent_context::{
    default_pinned_sink_kinds, estimate_items_tokens, CompactionGate, CompactionPlan,
    CompactionStrategy, ContextConfig, ContextManager, DeferredCompactor, DeferredConfig,
    DeferredOutcome, ExtractiveSummaryProvider, GateDecision, GateMarker, GateMarkerKind,
    GateProposal, LcmCompactionGate, MessageRole, OutputPart, SummaryProvider, TranscriptItem,
};

const MAX_INPUT_BYTES: u64 = 64 * 1024 * 1024;
const SUMMARY_PREFIX_CHARS: usize = 200;
const PREFIX_SURVIVAL_CHARS: usize = 120;
const MAX_FORCED_COMPACTIONS_PER_BOUNDARY: usize = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum, Serialize)]
#[serde(rename_all = "snake_case")]
enum SummaryProviderMode {
    /// The legacy LCM message-prefix summarizer.
    Lcm,
    /// The marker-only reducer wired into live AgentChat.
    LiveExtractive,
}

impl SummaryProviderMode {
    fn label(self) -> &'static str {
        match self {
            Self::Lcm => "lcm",
            Self::LiveExtractive => "live_extractive",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, ValueEnum, Serialize)]
#[serde(rename_all = "snake_case")]
enum Arm {
    /// No compaction: the full transcript (token ceiling and survival floor).
    Full,
    /// Current product path: LCM-style deterministic summary, no pinning.
    Summarize,
    /// Summary plus critical/handoff markers pinned verbatim as sinks.
    SummarizeSinks,
    /// No summary: sinks + retained user messages + eviction receipt.
    EvictSinks,
}

impl Arm {
    fn all() -> [Arm; 4] {
        [
            Arm::Full,
            Arm::Summarize,
            Arm::SummarizeSinks,
            Arm::EvictSinks,
        ]
    }
    fn label(self) -> &'static str {
        match self {
            Arm::Full => "full",
            Arm::Summarize => "summarize",
            Arm::SummarizeSinks => "summarize_sinks",
            Arm::EvictSinks => "evict_sinks",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, ValueEnum, Serialize)]
#[serde(rename_all = "snake_case")]
enum GateMode {
    /// The real LCM semantic-quality admission gate (fail closed).
    Lcm,
    /// Scripted admit-all: isolates the strategy comparison from refusals.
    AdmitAll,
    Both,
}

impl GateMode {
    fn runs(self) -> Vec<GateMode> {
        match self {
            GateMode::Both => vec![GateMode::Lcm, GateMode::AdmitAll],
            other => vec![other],
        }
    }
    fn label(self) -> &'static str {
        match self {
            GateMode::Lcm => "lcm",
            GateMode::AdmitAll => "admit_all",
            GateMode::Both => "both",
        }
    }
}

#[derive(Parser, Debug)]
#[command(name = "hsm-compaction-window-bench")]
#[command(
    about = "Replay LongMemEval through gate-controlled compaction and score evidence survival per strategy and window size"
)]
struct Cli {
    /// LongMemEval oracle JSON (repo-relative default assumes the repo root
    /// as working directory).
    #[arg(
        long,
        default_value = "external/LongMemEval/data/longmemeval_oracle.json"
    )]
    input: PathBuf,
    #[arg(
        long,
        default_value = "docs/company-os/evidence/runs/compaction_window_bench.json"
    )]
    output: PathBuf,
    /// Only the first N questions (JSON order).
    #[arg(long)]
    limit: Option<usize>,
    /// Distractor sessions pooled from other questions, interleaved with the
    /// evidence sessions in a seeded order.
    #[arg(long, default_value_t = 6)]
    distractor_sessions: usize,
    /// Preserved-recent-turn window sizes to sweep.
    #[arg(long, default_value = "2,4,8,16")]
    windows: String,
    /// Model context window given to the manager; compaction triggers at 90%.
    #[arg(long, default_value_t = 12_000)]
    context_window_tokens: u64,
    #[arg(long, value_enum, default_value = "both")]
    gate: GateMode,
    #[arg(long, default_value_t = 7)]
    seed: u64,
    /// Include every per-question row in the JSON artifact.
    #[arg(long, default_value_t = false)]
    raw: bool,
    /// Write the per-session date line as plain prose ("Session metadata:
    /// ...", the shape the LongMemEval harnesses wrote before 2026-09-12)
    /// instead of the tagged `Handoff:` line they write now. Shows what the real
    /// gate does to windows that carry no inventoriable marker.
    #[arg(long, default_value_t = false)]
    plain_metadata: bool,
    /// Summary implementation to exercise. The live AgentChat route uses
    /// live-extractive; lcm retains the historical benchmark comparison.
    #[arg(long, value_enum, default_value = "lcm")]
    summary_provider: SummaryProviderMode,
    /// Opt-in JSONL export of final model-visible contexts for a provider
    /// answer pass. Contains the original questions and conversation content;
    /// keep the output in a private run directory.
    #[arg(long)]
    answer_cases_output: Option<PathBuf>,
}

#[derive(Clone, Debug, Deserialize)]
struct Entry {
    question_id: String,
    question_type: String,
    question: String,
    answer: serde_json::Value,
    haystack_dates: Vec<String>,
    haystack_session_ids: Vec<String>,
    haystack_sessions: Vec<Vec<Turn>>,
    answer_session_ids: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct Turn {
    role: String,
    content: String,
}

#[derive(Clone, Debug)]
struct Session {
    id: String,
    date: String,
    turns: Vec<Turn>,
}

/// LCM-style deterministic summary and marker inventory, mirroring
/// `LcmContext::create_summary` / `inventory_for` so the bench measures the
/// product summarizer rather than a bench-only stand-in.
struct LcmStyleProvider {
    next_leaf: Cell<u64>,
}

fn role_name(role: MessageRole) -> &'static str {
    match role {
        MessageRole::System => "system",
        MessageRole::User => "user",
        MessageRole::Assistant => "assistant",
    }
}

fn item_turn(item: &TranscriptItem) -> (String, String) {
    match item {
        TranscriptItem::Message { role, content, .. } => {
            (role_name(*role).to_owned(), content.clone())
        }
        TranscriptItem::Compaction { summary } => ("summary".to_owned(), summary.clone()),
        TranscriptItem::ToolCall {
            name, arguments, ..
        } => ("assistant".to_owned(), format!("{name} {arguments}")),
        TranscriptItem::ToolOutput { parts, .. } => (
            "tool".to_owned(),
            parts
                .iter()
                .filter_map(|part| match part {
                    OutputPart::Text { text } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n"),
        ),
    }
}

impl SummaryProvider for LcmStyleProvider {
    fn summarize(&self, plan: &CompactionPlan) -> String {
        let mut text = String::from("[Summary of previous conversation]\n");
        for item in &plan.summarized {
            match item {
                TranscriptItem::Message { role, content, .. } => {
                    text.push_str(role_name(*role));
                    text.push_str(": ");
                    text.extend(content.chars().take(SUMMARY_PREFIX_CHARS));
                    text.push('\n');
                }
                // An earlier compaction folds in the way the LCM lane's
                // active-window pointer does: its first three lines only.
                // Evidence that only lived inside that summary is gone —
                // the gap pinned sinks close.
                TranscriptItem::Compaction { summary } => {
                    for line in summary.lines().take(3) {
                        text.push_str(line);
                        text.push('\n');
                    }
                }
                _ => {}
            }
        }
        let markers = self.inventory(plan);
        if !markers.is_empty() {
            text.push_str("[Preserved evidence]\n");
            for marker in markers {
                text.push_str("- ");
                text.push_str(&marker.evidence);
                text.push('\n');
            }
        }
        text.push_str("[End summary]");
        text
    }

    fn inventory(&self, plan: &CompactionPlan) -> Vec<GateMarker> {
        let turns: Vec<(String, String)> = plan.summarized.iter().map(item_turn).collect();
        inventory_markers(
            turns
                .iter()
                .map(|(role, content)| (role.as_str(), content.as_str())),
        )
        .into_iter()
        .map(|marker| GateMarker {
            kind: serde_json::from_value(
                serde_json::to_value(marker.kind).expect("marker kind serializes"),
            )
            .expect("marker kinds are name-compatible"),
            evidence: marker.evidence,
        })
        .collect()
    }

    fn rollback_pointer(&self, _plan: &CompactionPlan) -> String {
        let leaf = self.next_leaf.get();
        self.next_leaf.set(leaf + 1);
        format!("bench-leaf-{leaf}")
    }
}

struct AdmitAllGate;
impl CompactionGate for AdmitAllGate {
    fn admit(&self, _markers: &[GateMarker], _proposal: &GateProposal) -> GateDecision {
        GateDecision {
            admitted: true,
            refusal_reason: None,
            receipt: serde_json::json!({ "gate": "admit-all" }),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
struct RunRow {
    gate: &'static str,
    arm: &'static str,
    window: usize,
    question_id: String,
    question_type: String,
    tokens_final: u64,
    tokens_full: u64,
    evidence_turns: usize,
    verbatim_survived: usize,
    prefix_survived: usize,
    user_evidence_turns: usize,
    user_verbatim_survived: usize,
    assistant_evidence_turns: usize,
    assistant_verbatim_survived: usize,
    /// Evidence turns that contain every content word of the gold answer.
    answer_turns: usize,
    /// At least one answer-bearing turn survives verbatim.
    answer_turn_survived: bool,
    /// At least one answer-bearing turn survives by its 120-char prefix.
    answer_turn_prefix_survived: bool,
    installs: usize,
    refusals: usize,
    refusal_reasons: BTreeSet<String>,
    pinned_lines: usize,
}

#[derive(Serialize)]
struct AnswerCase<'a> {
    summary_provider: &'static str,
    lane: &'static str,
    gate: &'static str,
    arm: &'static str,
    window: usize,
    question_id: &'a str,
    question_type: &'a str,
    question: &'a str,
    reference: &'a serde_json::Value,
    context: &'a str,
    tokens_final: u64,
    installs: usize,
    refusals: usize,
}

#[derive(Clone, Debug, Default, Serialize)]
struct Aggregate {
    gate: String,
    arm: String,
    window: usize,
    questions: usize,
    /// Mean over questions of (verbatim-surviving evidence turns / evidence turns).
    verbatim_survival: f64,
    /// Same with the first 120 chars of each evidence turn (what a 200-char
    /// summary prefix can keep).
    prefix_survival: f64,
    /// Mean survival of user-role evidence turns (the retained-message
    /// channel keeps these) and assistant-role turns (only the window or a
    /// summary can keep these).
    user_survival: f64,
    assistant_survival: f64,
    /// Among questions with at least one answer-bearing evidence turn: the
    /// fraction where one such turn survives verbatim / by prefix.
    answer_turn_survival: f64,
    answer_turn_prefix_survival: f64,
    answer_turn_questions: usize,
    mean_tokens_final: f64,
    mean_tokens_full: f64,
    /// mean_tokens_final / mean_tokens_full.
    token_ratio: f64,
    /// Fraction of questions where at least one compaction was refused.
    refusal_rate: f64,
    mean_installs: f64,
    mean_pinned_lines: f64,
    refusal_reasons: BTreeMap<String, usize>,
}

#[derive(Serialize)]
struct Artifact {
    generated_at: String,
    input: String,
    questions: usize,
    distractor_sessions: usize,
    context_window_tokens: u64,
    windows: Vec<usize>,
    seed: u64,
    plain_metadata: bool,
    summary_provider: &'static str,
    method: &'static str,
    aggregates: Vec<Aggregate>,
    by_question_type: BTreeMap<String, Vec<Aggregate>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    raw: Vec<RunRow>,
}

fn load_entries(path: &PathBuf, limit: Option<usize>) -> anyhow::Result<Vec<Entry>> {
    let metadata = std::fs::metadata(path).with_context(|| format!("stat {}", path.display()))?;
    anyhow::ensure!(
        metadata.len() <= MAX_INPUT_BYTES,
        "input exceeds {MAX_INPUT_BYTES} bytes"
    );
    let raw = std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    let mut entries: Vec<Entry> = serde_json::from_str(&raw).context("parse LongMemEval json")?;
    if let Some(limit) = limit {
        entries.truncate(limit);
    }
    Ok(entries)
}

fn entry_sessions(entry: &Entry) -> Vec<Session> {
    entry
        .haystack_session_ids
        .iter()
        .zip(entry.haystack_dates.iter())
        .zip(entry.haystack_sessions.iter())
        .map(|((id, date), turns)| Session {
            id: id.clone(),
            date: date.clone(),
            turns: turns.clone(),
        })
        .collect()
}

/// Deterministic LCG for reproducible interleaving without a rand dep.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }
    fn shuffle<T>(&mut self, items: &mut [T]) {
        for index in (1..items.len()).rev() {
            let swap = (self.next() % (index as u64 + 1)) as usize;
            items.swap(index, swap);
        }
    }
}

/// One evidence turn: role plus trimmed content.
#[derive(Clone, Debug)]
struct Evidence {
    role: String,
    content: String,
}

fn build_transcript(
    entry: &Entry,
    pool: &[Session],
    entry_index: usize,
    distractors: usize,
    seed: u64,
    plain_metadata: bool,
) -> (Vec<Vec<TranscriptItem>>, Vec<Evidence>) {
    let own_ids: BTreeSet<&str> = entry
        .haystack_session_ids
        .iter()
        .map(String::as_str)
        .collect();
    let mut sessions = entry_sessions(entry);
    if !pool.is_empty() {
        let mut offset = (entry_index * 7919) % pool.len();
        let mut taken = 0usize;
        let mut scanned = 0usize;
        while taken < distractors && scanned < pool.len() {
            let candidate = &pool[offset];
            offset = (offset + 1) % pool.len();
            scanned += 1;
            if own_ids.contains(candidate.id.as_str()) {
                continue;
            }
            sessions.push(candidate.clone());
            taken += 1;
        }
    }
    let mut rng = Lcg(seed ^ (entry_index as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
    rng.shuffle(&mut sessions);

    let evidence: Vec<Evidence> = sessions
        .iter()
        .filter(|session| entry.answer_session_ids.contains(&session.id))
        .flat_map(|session| session.turns.iter())
        .map(|turn| Evidence {
            role: turn.role.clone(),
            content: turn.content.trim().to_owned(),
        })
        .filter(|turn| !turn.content.is_empty())
        .collect();

    let mut blocks: Vec<Vec<TranscriptItem>> = Vec::with_capacity(sessions.len() + 2);
    blocks.push(vec![TranscriptItem::user(
        "# AGENTS.md instructions\nAnswer the user's final question from the conversation \
         history. Session dates matter for temporal questions.\n</INSTRUCTIONS>",
    )]);
    for session in &sessions {
        let mut block = Vec::with_capacity(session.turns.len() + 1);
        // Written as a tagged handoff line so the LCM inventory can see the
        // date as a marker (the product harness writes this line too).
        block.push(TranscriptItem::user(if plain_metadata {
            format!(
                "Session metadata: this conversation took place on {}.",
                session.date
            )
        } else {
            session_metadata_line(&format!(
                "this conversation took place on {}.",
                session.date
            ))
        }));
        for turn in &session.turns {
            match turn.role.as_str() {
                "assistant" => block.push(TranscriptItem::assistant(turn.content.clone())),
                _ => block.push(TranscriptItem::user(turn.content.clone())),
            }
        }
        blocks.push(block);
    }
    blocks.push(vec![TranscriptItem::user(entry.question.clone())]);
    (blocks, evidence)
}

/// Model-visible text of everything except the final question item (the
/// question always survives and must not count as evidence).
fn context_text(manager: &ContextManager) -> String {
    let items = manager.items();
    let history = &items[..items.len().saturating_sub(1)];
    let mut text = String::new();
    for item in history {
        let (_, content) = item_turn(item);
        text.push_str(&content);
        text.push('\n');
    }
    text
}

/// Role-labelled prompt context for the optional answer pass. The final
/// question is sent separately by the runner so it cannot count as evidence.
fn answer_context(manager: &ContextManager) -> String {
    let items = manager.prompt_items();
    let mut text = String::new();
    for item in items.iter().take(items.len().saturating_sub(1)) {
        let (role, content) = item_turn(item);
        text.push_str(&role);
        text.push_str(": ");
        text.push_str(&content);
        text.push('\n');
    }
    text
}

fn answer_words(answer: &serde_json::Value) -> Vec<String> {
    let text = match answer {
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| word.len() >= 3)
        .map(str::to_owned)
        .collect()
}

fn config_for(arm: Arm, window: usize, context_window_tokens: u64) -> ContextConfig {
    let mut sink_kinds = default_pinned_sink_kinds();
    sink_kinds.push(GateMarkerKind::HandoffFact);
    ContextConfig {
        context_window_tokens: match arm {
            Arm::Full => u64::MAX / 4,
            _ => context_window_tokens,
        },
        compact_at_percent: 90,
        // The product keeps 64k of retained user messages under a 272k
        // window; scale that ratio to the bench window so retention cannot
        // by itself exceed the compaction threshold.
        retained_message_token_budget: usize::try_from(context_window_tokens * 64 / 272)
            .unwrap_or(usize::MAX),
        pinned_sink_token_budget: 1_024,
        min_preserved_recent_turns: window,
        compaction_strategy: match arm {
            Arm::EvictSinks => CompactionStrategy::EvictWithSinks,
            _ => CompactionStrategy::Summarize,
        },
        pinned_sink_kinds: match arm {
            Arm::SummarizeSinks | Arm::EvictSinks => sink_kinds,
            Arm::Full | Arm::Summarize => Vec::new(),
        },
        ..ContextConfig::default()
    }
}

struct Drive {
    installs: usize,
    refusals: usize,
    refusal_reasons: BTreeSet<String>,
}

fn settle(
    manager: &mut ContextManager,
    compactor: &mut DeferredCompactor,
    gate: &dyn CompactionGate,
    provider: &dyn SummaryProvider,
    drive: &mut Drive,
) {
    for _ in 0..MAX_FORCED_COMPACTIONS_PER_BOUNDARY {
        if !manager.should_compact() {
            return;
        }
        let before = manager.active_context_tokens();
        match compactor.force(manager, gate, provider) {
            DeferredOutcome::Installed { .. } => {
                drive.installs += 1;
                // A compaction that cannot shrink the context (window +
                // retained messages already exceed the threshold) would
                // only churn; stop and let the next boundary retry.
                if manager.active_context_tokens() >= before {
                    return;
                }
            }
            DeferredOutcome::Refused { reason } => {
                drive.refusals += 1;
                drive.refusal_reasons.insert(reason_class(&reason));
                return;
            }
            DeferredOutcome::Invalidated => continue,
            _ => return,
        }
    }
}

fn reason_class(reason: &str) -> String {
    if reason.contains("not scoreable") {
        "not_scoreable".to_owned()
    } else if reason.contains("critical markers lost") {
        "critical_markers_lost".to_owned()
    } else if reason.contains("recent") {
        "thin_recent_window".to_owned()
    } else if reason.contains("validation failed") {
        "trajectory_validation".to_owned()
    } else {
        reason.chars().take(60).collect()
    }
}

fn run_one(
    entry: &Entry,
    blocks: &[Vec<TranscriptItem>],
    evidence: &[Evidence],
    words: &[String],
    gate_mode: GateMode,
    arm: Arm,
    window: usize,
    context_window_tokens: u64,
    tokens_full: u64,
    summary_provider: SummaryProviderMode,
    capture_answer_context: bool,
) -> (RunRow, Option<String>) {
    let mut manager = ContextManager::new(config_for(arm, window, context_window_tokens));
    let mut compactor = DeferredCompactor::new(DeferredConfig::default());
    let provider: Box<dyn SummaryProvider> = match summary_provider {
        SummaryProviderMode::Lcm => Box::new(LcmStyleProvider {
            next_leaf: Cell::new(1),
        }),
        SummaryProviderMode::LiveExtractive => {
            Box::new(ExtractiveSummaryProvider::new("bench-live-extractive"))
        }
    };
    let lcm_gate = LcmCompactionGate;
    let admit_gate = AdmitAllGate;
    let gate: &dyn CompactionGate = match gate_mode {
        GateMode::AdmitAll => &admit_gate,
        _ => &lcm_gate,
    };
    let mut drive = Drive {
        installs: 0,
        refusals: 0,
        refusal_reasons: BTreeSet::new(),
    };
    for block in blocks {
        manager.record_items(block.iter().cloned());
        if arm != Arm::Full {
            settle(
                &mut manager,
                &mut compactor,
                gate,
                provider.as_ref(),
                &mut drive,
            );
        }
    }
    let text = context_text(&manager);
    let verbatim = |turn: &Evidence| text.contains(turn.content.as_str());
    let prefix = |turn: &Evidence| {
        let prefix: String = turn.content.chars().take(PREFIX_SURVIVAL_CHARS).collect();
        text.contains(&prefix)
    };
    let verbatim_survived = evidence.iter().filter(|turn| verbatim(turn)).count();
    let prefix_survived = evidence.iter().filter(|turn| prefix(turn)).count();
    let user_evidence: Vec<&Evidence> = evidence.iter().filter(|t| t.role == "user").collect();
    let assistant_evidence: Vec<&Evidence> =
        evidence.iter().filter(|t| t.role == "assistant").collect();
    let answer_bearing: Vec<&Evidence> = if words.is_empty() {
        Vec::new()
    } else {
        evidence
            .iter()
            .filter(|turn| {
                let lowered = turn.content.to_lowercase();
                words.iter().all(|w| lowered.contains(w))
            })
            .collect()
    };
    let pinned_lines = manager
        .items()
        .iter()
        .filter_map(hsm_agent_context::pinned_block_lines)
        .map(|lines| lines.len())
        .sum();
    let row = RunRow {
        gate: gate_mode.label(),
        arm: arm.label(),
        window,
        question_id: entry.question_id.clone(),
        question_type: entry.question_type.clone(),
        tokens_final: estimate_items_tokens(manager.items()),
        tokens_full,
        evidence_turns: evidence.len(),
        verbatim_survived,
        prefix_survived,
        user_evidence_turns: user_evidence.len(),
        user_verbatim_survived: user_evidence.iter().filter(|t| verbatim(t)).count(),
        assistant_evidence_turns: assistant_evidence.len(),
        assistant_verbatim_survived: assistant_evidence.iter().filter(|t| verbatim(t)).count(),
        answer_turns: answer_bearing.len(),
        answer_turn_survived: answer_bearing.iter().any(|t| verbatim(t)),
        answer_turn_prefix_survived: answer_bearing.iter().any(|t| prefix(t)),
        installs: drive.installs,
        refusals: drive.refusals,
        refusal_reasons: drive.refusal_reasons,
        pinned_lines,
    };
    let answer_context = capture_answer_context.then(|| answer_context(&manager));
    (row, answer_context)
}

fn aggregate(rows: &[RunRow]) -> Vec<Aggregate> {
    let mut groups: BTreeMap<(&str, &str, usize), Vec<&RunRow>> = BTreeMap::new();
    for row in rows {
        groups
            .entry((row.gate, row.arm, row.window))
            .or_default()
            .push(row);
    }
    let mut out = Vec::new();
    for ((gate, arm, window), rows) in groups {
        let n = rows.len() as f64;
        let mean = |f: &dyn Fn(&RunRow) -> f64| rows.iter().map(|r| f(r)).sum::<f64>() / n;
        let answer_rows: Vec<&&RunRow> = rows.iter().filter(|r| r.answer_turns > 0).collect();
        let answer_rate = |f: &dyn Fn(&RunRow) -> bool| {
            if answer_rows.is_empty() {
                0.0
            } else {
                answer_rows.iter().filter(|r| f(r)).count() as f64 / answer_rows.len() as f64
            }
        };
        let ratio_mean = |num: &dyn Fn(&RunRow) -> usize, den: &dyn Fn(&RunRow) -> usize| {
            let scored: Vec<f64> = rows
                .iter()
                .filter(|r| den(r) > 0)
                .map(|r| num(r) as f64 / den(r) as f64)
                .collect();
            if scored.is_empty() {
                0.0
            } else {
                scored.iter().sum::<f64>() / scored.len() as f64
            }
        };
        let mut reasons: BTreeMap<String, usize> = BTreeMap::new();
        for row in &rows {
            for reason in &row.refusal_reasons {
                *reasons.entry(reason.clone()).or_default() += 1;
            }
        }
        let mean_tokens_final = mean(&|r| r.tokens_final as f64);
        let mean_tokens_full = mean(&|r| r.tokens_full as f64);
        out.push(Aggregate {
            gate: gate.to_owned(),
            arm: arm.to_owned(),
            window,
            questions: rows.len(),
            verbatim_survival: mean(&|r| {
                if r.evidence_turns == 0 {
                    1.0
                } else {
                    r.verbatim_survived as f64 / r.evidence_turns as f64
                }
            }),
            prefix_survival: mean(&|r| {
                if r.evidence_turns == 0 {
                    1.0
                } else {
                    r.prefix_survived as f64 / r.evidence_turns as f64
                }
            }),
            user_survival: ratio_mean(&|r| r.user_verbatim_survived, &|r| r.user_evidence_turns),
            assistant_survival: ratio_mean(&|r| r.assistant_verbatim_survived, &|r| {
                r.assistant_evidence_turns
            }),
            answer_turn_survival: answer_rate(&|r| r.answer_turn_survived),
            answer_turn_prefix_survival: answer_rate(&|r| r.answer_turn_prefix_survived),
            answer_turn_questions: answer_rows.len(),
            mean_tokens_final,
            mean_tokens_full,
            token_ratio: if mean_tokens_full > 0.0 {
                mean_tokens_final / mean_tokens_full
            } else {
                0.0
            },
            refusal_rate: rows.iter().filter(|r| r.refusals > 0).count() as f64 / n,
            mean_installs: mean(&|r| r.installs as f64),
            mean_pinned_lines: mean(&|r| r.pinned_lines as f64),
            refusal_reasons: reasons,
        });
    }
    out
}

fn print_table(title: &str, aggregates: &[Aggregate]) {
    println!("\n### {title}\n");
    println!(
        "| gate | arm | window | verbatim | prefix | user | assistant | answer turn (verbatim / prefix) | tokens | ratio | refusals | installs | pinned |"
    );
    println!("|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|");
    for a in aggregates {
        println!(
            "| {} | {} | {} | {:.3} | {:.3} | {:.3} | {:.3} | {:.3} / {:.3} (n={}) | {:.0} | {:.3} | {:.3} | {:.2} | {:.1} |",
            a.gate,
            a.arm,
            a.window,
            a.verbatim_survival,
            a.prefix_survival,
            a.user_survival,
            a.assistant_survival,
            a.answer_turn_survival,
            a.answer_turn_prefix_survival,
            a.answer_turn_questions,
            a.mean_tokens_final,
            a.token_ratio,
            a.refusal_rate,
            a.mean_installs,
            a.mean_pinned_lines,
        );
    }
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let windows: Vec<usize> = cli
        .windows
        .split(',')
        .map(|w| {
            w.trim()
                .parse::<usize>()
                .context("window sizes must be integers")
        })
        .collect::<Result<_, _>>()?;
    anyhow::ensure!(!windows.is_empty(), "at least one window size");
    let entries = load_entries(&cli.input, cli.limit)?;
    anyhow::ensure!(!entries.is_empty(), "no questions loaded");

    // Pool every distinct session across all questions for distractors.
    let mut pool: Vec<Session> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for entry in &entries {
        for session in entry_sessions(entry) {
            if seen.insert(session.id.clone()) {
                pool.push(session);
            }
        }
    }

    let mut answer_writer = if let Some(path) = &cli.answer_cases_output {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        Some(BufWriter::new(options.open(path)?))
    } else {
        None
    };
    let mut rows: Vec<RunRow> = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let (blocks, evidence) = build_transcript(
            entry,
            &pool,
            index,
            cli.distractor_sessions,
            cli.seed,
            cli.plain_metadata,
        );
        let words = answer_words(&entry.answer);
        let all_items: Vec<TranscriptItem> = blocks.iter().flatten().cloned().collect();
        let tokens_full = estimate_items_tokens(&all_items);
        for gate_mode in cli.gate.runs() {
            for arm in Arm::all() {
                let arm_windows: &[usize] = if arm == Arm::Full {
                    &windows[..1]
                } else {
                    &windows
                };
                for &window in arm_windows {
                    let (row, context) = run_one(
                        entry,
                        &blocks,
                        &evidence,
                        &words,
                        gate_mode,
                        arm,
                        window,
                        cli.context_window_tokens,
                        tokens_full,
                        cli.summary_provider,
                        answer_writer.is_some(),
                    );
                    if let Some(writer) = answer_writer.as_mut() {
                        let answer_case = AnswerCase {
                            summary_provider: cli.summary_provider.label(),
                            lane: "longmemeval",
                            gate: row.gate,
                            arm: row.arm,
                            window: row.window,
                            question_id: &entry.question_id,
                            question_type: &entry.question_type,
                            question: &entry.question,
                            reference: &entry.answer,
                            context: context.as_deref().expect("requested answer context"),
                            tokens_final: row.tokens_final,
                            installs: row.installs,
                            refusals: row.refusals,
                        };
                        serde_json::to_writer(&mut *writer, &answer_case)?;
                        writer.write_all(b"\n")?;
                    }
                    rows.push(row);
                }
            }
        }
        if (index + 1) % 50 == 0 {
            eprintln!("processed {}/{} questions", index + 1, entries.len());
        }
    }
    if let Some(writer) = answer_writer.as_mut() {
        writer.flush()?;
    }

    let aggregates = aggregate(&rows);
    let mut by_question_type: BTreeMap<String, Vec<Aggregate>> = BTreeMap::new();
    let types: BTreeSet<&str> = rows.iter().map(|r| r.question_type.as_str()).collect();
    for question_type in types {
        let subset: Vec<RunRow> = rows
            .iter()
            .filter(|r| r.question_type == question_type)
            .cloned()
            .collect();
        by_question_type.insert(question_type.to_owned(), aggregate(&subset));
    }

    print_table("Overall", &aggregates);
    for (question_type, aggregates) in &by_question_type {
        print_table(question_type, aggregates);
    }

    let artifact = Artifact {
        generated_at: chrono::Utc::now().to_rfc3339(),
        input: cli.input.display().to_string(),
        questions: entries.len(),
        distractor_sessions: cli.distractor_sessions,
        context_window_tokens: cli.context_window_tokens,
        windows,
        seed: cli.seed,
        plain_metadata: cli.plain_metadata,
        summary_provider: cli.summary_provider.label(),
        method: "deterministic evidence-survival replay through hsm-agent-context DeferredCompactor; no LLM calls",
        aggregates,
        by_question_type,
        raw: if cli.raw { rows } else { Vec::new() },
    };
    if let Some(parent) = cli.output.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut writer = BufWriter::new(File::create(&cli.output)?);
    serde_json::to_writer_pretty(&mut writer, &artifact)?;
    writer.write_all(b"\n")?;
    writer.flush()?;
    eprintln!("wrote {}", cli.output.display());
    Ok(())
}
