use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{anyhow, Context};
use clap::Parser;
use futures_util::StreamExt;
use regex::Regex;
use reqwest::Client;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tracing_subscriber::EnvFilter;
use uuid::Uuid;

const MAX_LONGMEMEVAL_INPUT_BYTES: u64 = 64 * 1024 * 1024;
const MAX_LONGMEMEVAL_RESUME_BYTES: u64 = 64 * 1024 * 1024;
const MAX_AGENT_CHAT_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

use hyper_stigmergy::eval::{init_eval_env, longmemeval_quick_match, HsmRunner, HsmRunnerConfig};
use hyper_stigmergy::lcm::semantic_quality::session_metadata_line;
use hyper_stigmergy::llm::client::{LlmClient, Message};

#[derive(Parser, Debug)]
#[command(name = "hsm-longmemeval-agent-chat")]
#[command(about = "Run LongMemEval by replaying sessions through Company OS Agent-chat")]
struct Cli {
    #[arg(long)]
    input: PathBuf,

    #[arg(long)]
    output: PathBuf,

    #[arg(long)]
    limit: Option<usize>,

    #[arg(long)]
    company_id: Option<Uuid>,

    #[arg(long, default_value = "http://127.0.0.1:3847")]
    api_base: String,

    #[arg(long, default_value = "longmemeval-operator")]
    actor: String,

    #[arg(long, default_value_t = false)]
    resume: bool,

    #[arg(long, default_value_t = false)]
    no_quick_metrics: bool,

    #[arg(long, default_value_t = false)]
    side_by_side: bool,

    #[arg(long)]
    side_by_side_output: Option<PathBuf>,

    #[arg(long, default_value_t = 300)]
    request_timeout_secs: u64,

    #[arg(long, default_value_t = 3)]
    request_retries: usize,

    #[arg(long, default_value_t = 3)]
    request_retry_sleep_secs: u64,

    /// Inject extracted temporal fact sheet into preload + final prompt (matches `hsm-longmemeval --use-temporal-facts`).
    #[arg(long, default_value_t = false)]
    use_temporal_facts: bool,

    /// After the model answers, a second `agent-chat` call asks SUPPORTED/UNSUPPORTED vs the fact sheet;
    /// if unsupported, emit `information is insufficient` (matches `--with-verifier`).
    #[arg(long, default_value_t = false)]
    with_verifier: bool,

    /// For `temporal-reasoning` rows only: (1) extract a dated timeline, (2) answer from it — two turns on the thread.
    #[arg(long, default_value_t = false)]
    chain_of_thought: bool,
}

#[derive(Clone, Debug, Deserialize)]
struct LongMemEvalEntry {
    question_id: String,
    question_type: String,
    question: String,
    answer: serde_json::Value,
    question_date: String,
    haystack_dates: Vec<String>,
    haystack_sessions: Vec<Vec<HistoryTurn>>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct HistoryTurn {
    role: String,
    content: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PredictionRow {
    question_id: String,
    hypothesis: String,
}

#[derive(Clone, Debug, Serialize)]
struct QuickMetricRow {
    question_id: String,
    question_type: String,
    abstention: bool,
    quick_match: bool,
}

#[derive(Clone, Debug, Serialize)]
struct QuickMetricSummary {
    mode: String,
    input: String,
    output: String,
    total: usize,
    quick_accuracy: f64,
    by_question_type: BTreeMap<String, f64>,
}

#[derive(Clone, Debug, Serialize)]
struct SideBySideRow {
    question_id: String,
    agent_chat_hypothesis: String,
    eval_runner_hypothesis: String,
}

#[derive(Clone, Debug, Serialize)]
struct SideBySideSummary {
    total: usize,
    agent_chat_quick_accuracy: f64,
    eval_runner_quick_accuracy: f64,
    delta_agent_chat_minus_eval_runner: f64,
}

#[derive(Clone, Debug)]
struct TemporalFact {
    session_date: String,
    source_session: usize,
    source_turn: usize,
    role: String,
    entity: String,
    event: String,
    date_hint: String,
    raw: String,
}

#[derive(Debug, Deserialize)]
struct CompanyListResponse {
    companies: Vec<CompanyRow>,
}

#[derive(Debug, Deserialize)]
struct CompanyRow {
    id: Uuid,
}

#[derive(Debug, Serialize)]
struct AgentChatRequest<'a> {
    message: &'a str,
    actor: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    thread_id: Option<Uuid>,
}

#[derive(Debug, Deserialize)]
struct AgentChatResponse {
    reply: String,
    #[allow(dead_code)]
    actor: Option<String>,
    #[allow(dead_code)]
    company_id: Option<Uuid>,
    thread_id: Uuid,
}

fn answer_to_string(answer: &serde_json::Value) -> String {
    match answer {
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn temporal_markers() -> &'static [&'static str] {
    &[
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
        "mid-",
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
        "arrived",
        "pre-ordered",
        "bought",
        "attended",
        "washed",
        "started",
        "finished",
    ]
}

fn infer_entity(text: &str) -> String {
    let quoted = Regex::new(r#""([^"]+)"|'([^']+)'"#).expect("quoted regex");
    if let Some(c) = quoted.captures(text) {
        return c
            .get(1)
            .or_else(|| c.get(2))
            .map(|m| m.as_str().to_string())
            .unwrap_or_else(|| "unknown".to_string());
    }
    let proper =
        Regex::new(r"\b([A-Z][a-z]+(?:\s+[A-Z][a-zA-Z0-9.'-]+){0,3})\b").expect("proper regex");
    proper
        .captures(text)
        .and_then(|c| c.get(1).map(|m| m.as_str().to_string()))
        .unwrap_or_else(|| "unknown".to_string())
}

fn infer_date_hint(session_date: &str, text: &str) -> String {
    let lower = text.to_lowercase();
    let explicit = temporal_markers()
        .iter()
        .filter(|m| lower.contains(**m))
        .copied()
        .collect::<Vec<_>>();
    if explicit.is_empty() {
        session_date.to_string()
    } else {
        format!("{} | markers={}", session_date, explicit.join(","))
    }
}

fn extract_temporal_facts(sessions: &[(String, Vec<HistoryTurn>)]) -> Vec<TemporalFact> {
    let digit_re = Regex::new(r"\b\d{1,4}\b").expect("digit regex");
    let mut facts = Vec::new();
    for (session_idx, (date, session)) in sessions.iter().enumerate() {
        for (turn_idx, turn) in session.iter().enumerate() {
            let lower = turn.content.to_lowercase();
            // Word-boundary check: plain substring matching false-positived on
            // "summary" (contains "mar"), "maybe" (contains "may"), "today"
            // (contains "day"), etc., making the filter close to a no-op.
            // Match whole tokens instead; "mid-" stays a substring check
            // since it is an intentional hyphenated-word prefix marker.
            let words: std::collections::HashSet<&str> = lower
                .split(|c: char| !c.is_alphanumeric())
                .filter(|w| !w.is_empty())
                .collect();
            let temporal_hit = temporal_markers().iter().copied().any(|m| {
                if m.ends_with('-') {
                    lower.contains(m)
                } else {
                    words.contains(m)
                }
            }) || digit_re.is_match(&turn.content);
            if !temporal_hit {
                continue;
            }
            facts.push(TemporalFact {
                session_date: date.clone(),
                source_session: session_idx + 1,
                source_turn: turn_idx + 1,
                role: turn.role.clone(),
                entity: infer_entity(&turn.content),
                event: turn.content.chars().take(220).collect(),
                date_hint: infer_date_hint(date, &turn.content),
                raw: turn.content.replace('\n', " "),
            });
        }
    }
    facts
}

fn build_temporal_fact_block(sessions: &[(String, Vec<HistoryTurn>)]) -> String {
    let mut facts = extract_temporal_facts(sessions);
    facts.sort_by_key(|f| (f.source_session, f.source_turn));
    let user_facts = facts.iter().filter(|f| f.role == "user").take(28).map(|f| {
        format!(
            "- [S{}T{} session_date={} role={} date_hint={} entity={}] event={} | raw={}",
            f.source_session,
            f.source_turn,
            f.session_date,
            f.role,
            f.date_hint,
            f.entity,
            f.event,
            f.raw
        )
    });
    let assistant_facts = facts.iter().filter(|f| f.role != "user").take(12).map(|f| {
        format!(
            "- [S{}T{} session_date={} role={} date_hint={} entity={}] event={} | raw={}",
            f.source_session,
            f.source_turn,
            f.session_date,
            f.role,
            f.date_hint,
            f.entity,
            f.event,
            f.raw
        )
    });
    user_facts
        .chain(assistant_facts)
        .collect::<Vec<_>>()
        .join("\n")
}

fn render_session_replay(date: &str, session: &[HistoryTurn], idx: usize) -> String {
    let mut text = format!(
        "LongMemEval replay session {idx} on {date}.\nStore this as conversation memory for later recall.\n\nTranscript:\n"
    );
    for turn in session {
        text.push_str(&format!(
            "{}: {}\n",
            turn.role.to_ascii_uppercase(),
            turn.content
        ));
    }
    text.push_str("\nAcknowledge with exactly: OK");
    text
}

fn build_final_temporal_prompt(entry: &LongMemEvalEntry, temporal_facts: &str) -> String {
    format!(
        "Current Date: {}\nQuestion: {}\n\nTemporal fact sheet (prefer user facts over assistant advice):\n{}\n\nRules:\n1) Resolve temporal order from explicit dated facts only.\n2) If evidence is missing or conflicting, answer exactly: information is insufficient.\n3) Return only the final short answer string, no explanation.",
        entry.question_date, entry.question, temporal_facts
    )
}

fn build_verifier_prompt(question: &str, hypothesis: &str, temporal_facts: &str) -> String {
    format!(
        "You are a strict verifier.\nQuestion: {}\nCandidate answer: {}\nTemporal fact sheet:\n{}\n\nRespond with exactly one token:\n- SUPPORTED (candidate is directly supported by explicit temporal facts)\n- UNSUPPORTED (missing/conflicting support)\nNo other text.",
        question, hypothesis, temporal_facts
    )
}

/// True if the verifier's reply is the SUPPORTED verdict (`build_verifier_prompt` asks for
/// exactly one token: SUPPORTED or UNSUPPORTED). Matches the token itself rather than
/// checking `.contains("SUPPORTED")`, since "UNSUPPORTED" contains "SUPPORTED" as a substring
/// and would otherwise be misread as a SUPPORTED verdict. Same pattern as the sibling verifier
/// in `hsm_longmemeval.rs::verify_answer`.
fn verifier_says_supported(reply: &str) -> bool {
    reply
        .to_ascii_uppercase()
        .trim_start()
        .starts_with("SUPPORTED")
}

/// Same shape as `hsm_longmemeval` `render_sessions_for_cot` — full haystack for CoT timeline extraction.
fn render_sessions_for_cot(sessions: &[(String, Vec<HistoryTurn>)]) -> String {
    let mut out = String::new();
    for (idx, (date, session)) in sessions.iter().enumerate() {
        out.push_str(&format!("\n--- Session {} (date: {}) ---\n", idx + 1, date));
        for turn in session {
            out.push_str(&format!(
                "{}: {}\n",
                turn.role.to_ascii_uppercase(),
                turn.content.replace('\n', " ")
            ));
        }
    }
    out
}

fn build_simple_final_prompt(entry: &LongMemEvalEntry) -> String {
    format!(
        "Current Date: {}\nQuestion: {}\nAnswer briefly and directly. If unsupported by prior sessions, say information is insufficient.",
        entry.question_date, entry.question
    )
}

struct RunCotParams<'a> {
    api_base: &'a str,
    company_id: Uuid,
    actor: &'a str,
    entry: &'a LongMemEvalEntry,
    sessions: &'a [(String, Vec<HistoryTurn>)],
    temporal_facts: &'a str,
    use_temporal_facts: bool,
    retries: usize,
    retry_sleep_secs: u64,
}

/// Two-turn CoT over Rust `agent-chat` (timeline extract → answer), mirroring `hsm-longmemeval` when `--chain-of-thought` is set.
async fn run_cot_agent_chat(client: &Client, p: RunCotParams<'_>) -> anyhow::Result<String> {
    let RunCotParams {
        api_base,
        company_id,
        actor,
        entry,
        sessions,
        temporal_facts,
        use_temporal_facts,
        retries,
        retry_sleep_secs,
    } = p;
    let sessions_text = render_sessions_for_cot(sessions);
    let extract_msg = format!(
        "Current Date: {}\n\
         Below are conversation sessions in chronological order.\n\
         {}\n\n\
         Task: Extract EVERY date-anchored event mentioned by the USER across all sessions.\n\
         Format each event as one line:\n\
         [SESSION_DATE] [S<n>T<m>] USER: <concise event description>\n\
         Also include notable assistant confirmations or corrections where the date is clear.\n\
         List all events in chronological order by session date. Be exhaustive — miss nothing.",
        entry.question_date, sessions_text
    );
    let r1 = agent_chat_call_with_retry(
        client,
        AgentChatRetryParams {
            api_base,
            company_id,
            actor,
            thread_id: None,
            message: &extract_msg,
            retries,
            retry_sleep_secs,
        },
    )
    .await?;
    let timeline = r1.reply;
    let facts_section = if use_temporal_facts && !temporal_facts.trim().is_empty() {
        format!("\nAuxiliary temporal facts:\n{temporal_facts}\n")
    } else {
        String::new()
    };
    let answer_msg = format!(
        "Current Date: {}\n\
         Extracted event timeline (chronological):\n{}\n\
         {}\n\
         Rules:\n\
         1. Use ONLY events in the timeline above — do NOT invent dates or events.\n\
         2. Resolve temporal order strictly from the timeline.\n\
         3. If the timeline does not contain enough information to answer, respond exactly: information is insufficient\n\
         4. End your response with exactly this line (no extra words):\n\
         ANSWER: <concise short answer — a name, date, count, or short phrase>\n\n\
         Question: {}",
        entry.question_date, timeline, facts_section, entry.question
    );
    let r2 = agent_chat_call_with_retry(
        client,
        AgentChatRetryParams {
            api_base,
            company_id,
            actor,
            thread_id: Some(r1.thread_id),
            message: &answer_msg,
            retries,
            retry_sleep_secs,
        },
    )
    .await?;
    Ok(r2.reply)
}

async fn resolve_company_id(
    client: &Client,
    api_base: &str,
    explicit: Option<Uuid>,
) -> anyhow::Result<Uuid> {
    if let Some(id) = explicit {
        return Ok(id);
    }
    let url = format!("{}/api/company/companies", api_base.trim_end_matches('/'));
    let resp = client.get(url).send().await?;
    let list: CompanyListResponse = read_json_response_limited(resp, MAX_AGENT_CHAT_RESPONSE_BYTES)
        .await
        .context("parse company list response")?;
    list.companies
        .first()
        .map(|c| c.id)
        .ok_or_else(|| anyhow!("no companies found; pass --company-id"))
}

async fn agent_chat_call(
    client: &Client,
    api_base: &str,
    company_id: Uuid,
    actor: &str,
    thread_id: Option<Uuid>,
    message: &str,
) -> anyhow::Result<AgentChatResponse> {
    let url = format!(
        "{}/api/company/companies/{}/agent-chat",
        api_base.trim_end_matches('/'),
        company_id
    );
    let req = AgentChatRequest {
        message,
        actor,
        thread_id,
    };
    let resp = client.post(url).json(&req).send().await?;
    read_json_response_limited(resp, MAX_AGENT_CHAT_RESPONSE_BYTES)
        .await
        .context("parse agent-chat response")
}

/// True if `e` (or any cause in its chain) looks like a transient failure worth retrying.
///
/// `agent_chat_call` wraps HTTP-status and body-read failures in
/// `.context("parse agent-chat response")`, and reqwest's own `send()` errors keep their real
/// cause (e.g. "operation timed out") in their `source()` rather than their top-level Display.
/// `anyhow::Error::to_string()` only shows the outermost message, so checking it alone never
/// sees any of these substrings. Walk the full cause chain instead.
fn is_retryable_error(e: &anyhow::Error) -> bool {
    e.chain().any(|cause| {
        let msg = cause.to_string();
        msg.contains("operation timed out")
            || msg.contains("timed out")
            || msg.contains("500 Internal Server Error")
            || msg.contains("502 Bad Gateway")
            || msg.contains("503 Service Unavailable")
            || msg.contains("504 Gateway Timeout")
    })
}

struct AgentChatRetryParams<'a> {
    api_base: &'a str,
    company_id: Uuid,
    actor: &'a str,
    thread_id: Option<Uuid>,
    message: &'a str,
    retries: usize,
    retry_sleep_secs: u64,
}

async fn agent_chat_call_with_retry(
    client: &Client,
    p: AgentChatRetryParams<'_>,
) -> anyhow::Result<AgentChatResponse> {
    let AgentChatRetryParams {
        api_base,
        company_id,
        actor,
        thread_id,
        message,
        retries,
        retry_sleep_secs,
    } = p;
    let attempts = retries.max(1);
    for attempt in 1..=attempts {
        match agent_chat_call(client, api_base, company_id, actor, thread_id, message).await {
            Ok(resp) => return Ok(resp),
            Err(e) => {
                let retryable = is_retryable_error(&e);
                if retryable && attempt < attempts {
                    eprintln!(
                        "agent-chat retryable error (attempt {attempt}/{attempts}): {e}; sleeping {}s",
                        retry_sleep_secs
                    );
                    tokio::time::sleep(Duration::from_secs(retry_sleep_secs)).await;
                    continue;
                }
                return Err(e);
            }
        }
    }
    Err(anyhow!("unreachable retry loop"))
}

async fn run_eval_hsm(entry: &LongMemEvalEntry) -> anyhow::Result<String> {
    let mut runner = HsmRunner::with_config(LlmClient::new()?, HsmRunnerConfig::default());
    let mut sessions: Vec<(String, Vec<HistoryTurn>)> = entry
        .haystack_dates
        .iter()
        .cloned()
        .zip(entry.haystack_sessions.iter().cloned())
        .collect();
    sessions.sort_by(|a, b| a.0.cmp(&b.0));
    for (idx, (date, session)) in sessions.iter().enumerate() {
        let mut messages = Vec::with_capacity(session.len() + 1);
        messages.push(Message::user(session_metadata_line(&format!(
            "this conversation took place on {date}."
        ))));
        for turn in session {
            match turn.role.as_str() {
                "user" => messages.push(Message::user(turn.content.clone())),
                "assistant" => messages.push(Message::assistant(turn.content.clone())),
                other => messages.push(Message {
                    role: other.to_string(),
                    content: turn.content.clone(),
                    external_source: None,
                }),
            }
        }
        runner.ingest_session_history(
            &entry.question_id,
            "longmemeval",
            (idx + 1) as u32,
            &messages,
        );
    }
    let question_prompt = format!(
        "Current Date: {}\nQuestion: {}\nAnswer briefly and directly. If unsupported by prior sessions, say information is insufficient.",
        entry.question_date, entry.question
    );
    let (response, _ctx, _pt, _ct, err) = runner
        .answer_query(
            &entry.question_id,
            "longmemeval",
            (sessions.len() + 1) as u32,
            &[],
            &question_prompt,
            true,
        )
        .await;
    // A runner-level failure surfaces as `response` already containing an
    // in-band "[ERROR: ...]" string (see EvalRuntime's failed_with_events),
    // which was previously returned as Ok(..) and scored as a wrong answer.
    // Propagate it as an Err instead so the caller's
    // `.unwrap_or_else(|e| format!("[ERROR: eval-runner failed: {e}]"))`
    // labels it consistently with a real execution failure.
    if let Some(err) = err {
        return Err(anyhow!(err));
    }
    Ok(response)
}

fn summarize_quick_metrics(
    mode: String,
    input: String,
    output: String,
    rows: &[QuickMetricRow],
) -> QuickMetricSummary {
    let total = rows.len();
    let correct = rows.iter().filter(|r| r.quick_match).count();
    let mut grouped_counts: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for row in rows {
        let entry = grouped_counts
            .entry(row.question_type.clone())
            .or_insert((0usize, 0usize));
        entry.0 += 1;
        if row.quick_match {
            entry.1 += 1;
        }
    }
    let by_question_type = grouped_counts
        .into_iter()
        .map(|(k, (n, c))| (k, if n == 0 { 0.0 } else { c as f64 / n as f64 }))
        .collect::<BTreeMap<_, _>>();
    QuickMetricSummary {
        mode,
        input,
        output,
        total,
        quick_accuracy: if total == 0 {
            0.0
        } else {
            correct as f64 / total as f64
        },
        by_question_type,
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    init_eval_env();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("warn,hsm_longmemeval_agent_chat=info")),
        )
        .compact()
        .init();

    let cli = Cli::parse();
    let text = read_text_file_limited(&cli.input, MAX_LONGMEMEVAL_INPUT_BYTES)
        .with_context(|| format!("read {}", cli.input.display()))?;
    let mut entries: Vec<LongMemEvalEntry> =
        serde_json::from_str(&text).with_context(|| "parse LongMemEval JSON")?;
    if let Some(limit) = cli.limit {
        entries.truncate(limit);
    }

    if let Some(parent) = cli.output.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let mut completed = BTreeSet::new();
    if cli.resume && cli.output.exists() {
        let existing = read_text_file_limited(&cli.output, MAX_LONGMEMEVAL_RESUME_BYTES)?;
        for line in existing.lines().filter(|l| !l.trim().is_empty()) {
            if let Ok(row) = serde_json::from_str::<PredictionRow>(line) {
                completed.insert(row.question_id);
            }
        }
    }
    let out_file = if cli.resume && cli.output.exists() {
        std::fs::OpenOptions::new().append(true).open(&cli.output)?
    } else {
        File::create(&cli.output)?
    };
    let mut out = BufWriter::new(out_file);

    let http = Client::builder()
        .timeout(Duration::from_secs(cli.request_timeout_secs.max(30)))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let company_id = resolve_company_id(&http, &cli.api_base, cli.company_id).await?;
    eprintln!("using company_id={company_id}");

    let mut quick_rows = Vec::new();
    let mut side_rows = Vec::new();
    let mut eval_quick_rows = Vec::new();

    for entry in &entries {
        if completed.contains(&entry.question_id) {
            eprintln!("skipping completed {}", entry.question_id);
            continue;
        }
        let mut sessions: Vec<(String, Vec<HistoryTurn>)> = entry
            .haystack_dates
            .iter()
            .cloned()
            .zip(entry.haystack_sessions.iter().cloned())
            .collect();
        sessions.sort_by(|a, b| a.0.cmp(&b.0));
        let temporal_facts = build_temporal_fact_block(&sessions);

        let mut hypothesis = String::new();

        // Chain-of-thought: same semantics as `hsm-longmemeval --chain-of-thought` (two focused turns).
        if cli.chain_of_thought && entry.question_type == "temporal-reasoning" {
            match run_cot_agent_chat(
                &http,
                RunCotParams {
                    api_base: &cli.api_base,
                    company_id,
                    actor: &cli.actor,
                    entry,
                    sessions: &sessions,
                    temporal_facts: &temporal_facts,
                    use_temporal_facts: cli.use_temporal_facts,
                    retries: cli.request_retries,
                    retry_sleep_secs: cli.request_retry_sleep_secs,
                },
            )
            .await
            {
                Ok(mut cot_reply) => {
                    if cli.with_verifier && !temporal_facts.trim().is_empty() {
                        let verifier_prompt =
                            build_verifier_prompt(&entry.question, &cot_reply, &temporal_facts);
                        match agent_chat_call_with_retry(
                            &http,
                            AgentChatRetryParams {
                                api_base: &cli.api_base,
                                company_id,
                                actor: &cli.actor,
                                thread_id: None,
                                message: &verifier_prompt,
                                retries: cli.request_retries,
                                retry_sleep_secs: cli.request_retry_sleep_secs,
                            },
                        )
                        .await
                        {
                            Ok(verifier_resp) => {
                                if !verifier_says_supported(&verifier_resp.reply) {
                                    cot_reply = "information is insufficient".to_string();
                                }
                            }
                            Err(e) => {
                                eprintln!(
                                    "verifier agent-chat failed for {} (keeping CoT answer): {e}",
                                    entry.question_id
                                );
                            }
                        }
                    }
                    hypothesis = cot_reply.trim().to_string();
                }
                Err(e) => {
                    eprintln!(
                        "CoT timeline path failed for {}, falling back to replay flow: {e}",
                        entry.question_id
                    );
                }
            }
        }

        if hypothesis.is_empty() {
            let mut thread_id = None;
            if cli.use_temporal_facts && !temporal_facts.trim().is_empty() {
                let preload = format!(
                    "LongMemEval temporal memory preload for {}. Store these as high-priority timeline facts for subsequent question answering:\n\n{}",
                    entry.question_id, temporal_facts
                );
                let preload_resp = agent_chat_call_with_retry(
                    &http,
                    AgentChatRetryParams {
                        api_base: &cli.api_base,
                        company_id,
                        actor: &cli.actor,
                        thread_id,
                        message: &preload,
                        retries: cli.request_retries,
                        retry_sleep_secs: cli.request_retry_sleep_secs,
                    },
                )
                .await
                .with_context(|| format!("temporal preload for {}", entry.question_id))?;
                thread_id = Some(preload_resp.thread_id);
            }
            for (idx, (date, session)) in sessions.iter().enumerate() {
                let replay_msg = render_session_replay(date, session, idx + 1);
                let replay_resp = agent_chat_call_with_retry(
                    &http,
                    AgentChatRetryParams {
                        api_base: &cli.api_base,
                        company_id,
                        actor: &cli.actor,
                        thread_id,
                        message: &replay_msg,
                        retries: cli.request_retries,
                        retry_sleep_secs: cli.request_retry_sleep_secs,
                    },
                )
                .await
                .with_context(|| format!("replay session for {}", entry.question_id))?;
                thread_id = Some(replay_resp.thread_id);
            }

            let final_prompt = if cli.use_temporal_facts && !temporal_facts.trim().is_empty() {
                build_final_temporal_prompt(entry, &temporal_facts)
            } else {
                build_simple_final_prompt(entry)
            };
            let final_resp = agent_chat_call_with_retry(
                &http,
                AgentChatRetryParams {
                    api_base: &cli.api_base,
                    company_id,
                    actor: &cli.actor,
                    thread_id,
                    message: &final_prompt,
                    retries: cli.request_retries,
                    retry_sleep_secs: cli.request_retry_sleep_secs,
                },
            )
            .await
            .with_context(|| format!("final question for {}", entry.question_id))?;
            hypothesis = final_resp.reply.trim().to_string();

            if cli.with_verifier && !temporal_facts.trim().is_empty() {
                let verifier_prompt =
                    build_verifier_prompt(&entry.question, &hypothesis, &temporal_facts);
                let verifier_resp = agent_chat_call_with_retry(
                    &http,
                    AgentChatRetryParams {
                        api_base: &cli.api_base,
                        company_id,
                        actor: &cli.actor,
                        thread_id: Some(final_resp.thread_id),
                        message: &verifier_prompt,
                        retries: cli.request_retries,
                        retry_sleep_secs: cli.request_retry_sleep_secs,
                    },
                )
                .await
                .with_context(|| format!("verifier check for {}", entry.question_id))?;
                if !verifier_says_supported(&verifier_resp.reply) {
                    hypothesis = "information is insufficient".to_string();
                }
            }
        }

        let pred = PredictionRow {
            question_id: entry.question_id.clone(),
            hypothesis: hypothesis.clone(),
        };
        writeln!(out, "{}", serde_json::to_string(&pred)?)?;
        out.flush()?;

        if !cli.no_quick_metrics {
            quick_rows.push(QuickMetricRow {
                question_id: entry.question_id.clone(),
                question_type: entry.question_type.clone(),
                abstention: entry.question_id.ends_with("_abs"),
                quick_match: longmemeval_quick_match::quick_match(
                    &answer_to_string(&entry.answer),
                    &hypothesis,
                    entry.question_id.ends_with("_abs"),
                    entry.question_type.as_str(),
                ),
            });
        }

        if cli.side_by_side {
            let eval_hypothesis = run_eval_hsm(entry)
                .await
                .unwrap_or_else(|e| format!("[ERROR: eval-runner failed: {e}]"));
            side_rows.push(SideBySideRow {
                question_id: entry.question_id.clone(),
                agent_chat_hypothesis: hypothesis.clone(),
                eval_runner_hypothesis: eval_hypothesis.clone(),
            });
            if !cli.no_quick_metrics {
                eval_quick_rows.push(QuickMetricRow {
                    question_id: entry.question_id.clone(),
                    question_type: entry.question_type.clone(),
                    abstention: entry.question_id.ends_with("_abs"),
                    quick_match: longmemeval_quick_match::quick_match(
                        &answer_to_string(&entry.answer),
                        &eval_hypothesis,
                        entry.question_id.ends_with("_abs"),
                        entry.question_type.as_str(),
                    ),
                });
            }
        }
    }
    out.flush()?;

    if !cli.no_quick_metrics {
        let summary = summarize_quick_metrics(
            "agent-chat-runtime".to_string(),
            cli.input.display().to_string(),
            cli.output.display().to_string(),
            &quick_rows,
        );
        println!("{}", serde_json::to_string_pretty(&summary)?);

        if cli.side_by_side {
            let eval_summary = summarize_quick_metrics(
                "eval-runner".to_string(),
                cli.input.display().to_string(),
                "in-memory".to_string(),
                &eval_quick_rows,
            );
            println!("{}", serde_json::to_string_pretty(&eval_summary)?);
            let side_summary = SideBySideSummary {
                total: quick_rows.len(),
                agent_chat_quick_accuracy: summary.quick_accuracy,
                eval_runner_quick_accuracy: eval_summary.quick_accuracy,
                delta_agent_chat_minus_eval_runner: summary.quick_accuracy
                    - eval_summary.quick_accuracy,
            };
            println!("{}", serde_json::to_string_pretty(&side_summary)?);
        }
    }

    if cli.side_by_side {
        let path = cli.side_by_side_output.clone().unwrap_or_else(|| {
            let mut p = cli.output.clone();
            let stem = p
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("longmemeval_agent_chat");
            p.set_file_name(format!("{stem}.side_by_side.jsonl"));
            p
        });
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut out_side = BufWriter::new(File::create(&path)?);
        for row in &side_rows {
            writeln!(out_side, "{}", serde_json::to_string(row)?)?;
        }
        out_side.flush()?;
        eprintln!("wrote side-by-side rows to {}", path.display());
    }

    Ok(())
}

fn read_text_file_limited(path: &Path, max_bytes: u64) -> anyhow::Result<String> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        anyhow::bail!("{} is not a regular file", path.display());
    }
    if meta.len() > max_bytes {
        anyhow::bail!("{} exceeds {max_bytes} bytes", path.display());
    }
    Ok(std::fs::read_to_string(path)?)
}

async fn read_json_response_limited<T: DeserializeOwned>(
    resp: reqwest::Response,
    max_bytes: usize,
) -> anyhow::Result<T> {
    let status = resp.status();
    let mut body = Vec::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        if body.len().saturating_add(chunk.len()) > max_bytes {
            anyhow::bail!("HTTP response exceeded {max_bytes} bytes");
        }
        body.extend_from_slice(&chunk);
    }
    if !status.is_success() {
        let snippet: String = String::from_utf8_lossy(&body).chars().take(500).collect();
        anyhow::bail!("HTTP {status}: {snippet}");
    }
    Ok(serde_json::from_slice(&body)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifier_says_supported_accepts_supported_verdict() {
        assert!(verifier_says_supported("SUPPORTED"));
        assert!(verifier_says_supported("supported"));
        assert!(verifier_says_supported("  SUPPORTED\n"));
    }

    #[test]
    fn verifier_says_supported_rejects_unsupported_verdict() {
        // Regression: "UNSUPPORTED" contains "SUPPORTED" as a substring, so a naive
        // `.contains("SUPPORTED")` check would wrongly treat this as a SUPPORTED verdict and
        // never downgrade the hypothesis.
        assert!(!verifier_says_supported("UNSUPPORTED"));
        assert!(!verifier_says_supported("unsupported"));
        assert!(!verifier_says_supported("  UNSUPPORTED\n"));
    }

    #[test]
    fn is_retryable_error_detects_http_5xx_hidden_behind_context() {
        // Regression: `agent_chat_call` wraps the "HTTP 503 ..." bail! in
        // `.context("parse agent-chat response")`, so `e.to_string()` alone only shows "parse
        // agent-chat response" and never the status text. The chain walk must still find it.
        let inner = anyhow!("HTTP 503 Service Unavailable: upstream overloaded");
        let wrapped = inner.context("parse agent-chat response");
        assert_eq!(wrapped.to_string(), "parse agent-chat response");
        assert!(is_retryable_error(&wrapped));
    }

    #[test]
    fn is_retryable_error_detects_502_and_504() {
        let bad_gateway = anyhow!("HTTP 502 Bad Gateway: ").context("parse agent-chat response");
        assert!(is_retryable_error(&bad_gateway));

        let gateway_timeout =
            anyhow!("HTTP 504 Gateway Timeout: ").context("parse agent-chat response");
        assert!(is_retryable_error(&gateway_timeout));
    }

    #[test]
    fn is_retryable_error_rejects_non_retryable_error() {
        let inner = anyhow!("HTTP 400 Bad Request: invalid payload");
        let wrapped = inner.context("parse agent-chat response");
        assert!(!is_retryable_error(&wrapped));
    }
}
