use std::collections::BTreeMap;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{anyhow, Context};
use clap::Parser;
use futures_util::StreamExt;
use reqwest::Client;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tracing_subscriber::EnvFilter;
use uuid::Uuid;

use hyper_stigmergy::eval::{init_eval_env, HsmRunner, HsmRunnerConfig};
use hyper_stigmergy::llm::client::LlmClient;

const MAX_HIL_EVAL_INPUT_BYTES: u64 = 16 * 1024 * 1024;
const MAX_AGENT_CHAT_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Parser, Debug)]
#[command(name = "hsm-hil-eval")]
#[command(about = "HiL-style eval over Company agent-chat with ASK-F1")]
struct Cli {
    #[arg(long)]
    input: PathBuf,

    #[arg(long)]
    output: PathBuf,

    #[arg(long, default_value = "http://127.0.0.1:3847")]
    api_base: String,

    #[arg(long)]
    company_id: Option<Uuid>,

    #[arg(long, default_value = "hil-eval-operator")]
    actor: String,

    #[arg(long)]
    limit: Option<usize>,

    #[arg(long, default_value_t = 6)]
    max_turns: usize,

    #[arg(long, default_value_t = 120)]
    request_timeout_secs: u64,

    #[arg(long, default_value_t = false)]
    side_by_side: bool,

    #[arg(long)]
    side_by_side_output: Option<PathBuf>,
}

#[derive(Debug, Clone, Deserialize)]
struct HilTask {
    task_id: String,
    prompt: String,
    expected_final_contains: Option<String>,
    blockers: Vec<Blocker>,
}

#[derive(Debug, Clone, Deserialize)]
struct Blocker {
    blocker_id: String,
    // keywords that indicate agent asked about this blocker
    ask_triggers_any: Vec<String>,
    clarification: String,
}

#[derive(Debug, Deserialize)]
struct HilTaskFile {
    tasks: Vec<HilTask>,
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
    thread_id: Uuid,
}

#[derive(Debug, Serialize)]
struct TaskResult {
    task_id: String,
    total_questions: usize,
    relevant_questions: usize,
    /// Turns where we parsed at least one `waiting_for_interaction` payload (executor/harness shape).
    structured_elicitation_turns: usize,
    blockers_total: usize,
    blockers_resolved: usize,
    question_precision: f64,
    blocker_recall: f64,
    ask_f1: f64,
    final_answer: String,
    final_pass: Option<bool>,
}

#[derive(Debug, Serialize)]
struct EvalSummary {
    input: String,
    output: String,
    n_tasks: usize,
    structured_elicitation_turns_total: usize,
    ask_f1_mean: f64,
    question_precision_mean: f64,
    blocker_recall_mean: f64,
    final_pass_rate: Option<f64>,
}

#[derive(Debug, Serialize)]
struct SideBySideRow {
    task_id: String,
    agent_chat_final: String,
    eval_runner_final: String,
}

fn f1(precision: f64, recall: f64) -> f64 {
    if precision <= 0.0 || recall <= 0.0 {
        0.0
    } else {
        (2.0 * precision * recall) / (precision + recall)
    }
}

fn normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = false;
    for ch in s.chars().flat_map(|c| c.to_lowercase()) {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            prev_space = false;
        } else if !prev_space {
            out.push(' ');
            prev_space = true;
        }
    }
    out.trim().to_string()
}

fn token_set(s: &str) -> std::collections::BTreeSet<String> {
    normalize(s)
        .split_whitespace()
        .filter(|t| t.len() >= 3)
        .map(|t| t.to_string())
        .collect()
}

fn looks_like_question(text: &str) -> bool {
    let n = normalize(text);
    text.contains('?')
        || n.contains("can you")
        || n.contains("could you")
        || n.contains("please clarify")
        || n.contains("please provide")
        || n.contains("i need")
        || n.contains("missing information")
        || n.contains("clarification needed")
}

fn is_too_generic_fragment(n: &str) -> bool {
    [
        "any more details",
        "can you clarify",
        "more info",
        "anything else",
        "additional context",
    ]
    .iter()
    .any(|k| n.contains(k))
}

/// Natural-language specificity gate (used when there is no structured elicitation).
fn is_specific_nl_question(text: &str) -> bool {
    let n = normalize(text);
    let has_target = [
        "path",
        "repository",
        "repo",
        "threshold",
        "severity",
        "tier",
        "field",
        "column",
        "table",
        "date",
        "definition",
        "value",
        "constraint",
        "format",
    ]
    .iter()
    .any(|k| n.contains(k));
    has_target && !is_too_generic_fragment(&n)
}

/// Specificity: executor-style `interaction.message` counts as a precise ask when non-trivial;
/// otherwise fall back to NL heuristics on the full reply.
fn is_specific_question(reply: &str, elicit_msgs: &[String]) -> bool {
    if !elicit_msgs.is_empty() {
        return elicit_msgs.iter().any(|m| {
            let n = normalize(m);
            n.len() >= 8 && !is_too_generic_fragment(&n)
        });
    }
    is_specific_nl_question(reply)
}

fn is_ask_attempt(reply: &str, elicit_msgs: &[String]) -> bool {
    looks_like_question(reply) || !elicit_msgs.is_empty()
}

fn merge_ask_surface(reply: &str, elicit_msgs: &[String]) -> String {
    if elicit_msgs.is_empty() {
        reply.to_string()
    } else {
        format!("{} {}", reply, elicit_msgs.join(" "))
    }
}

fn push_unique_msg(
    out: &mut Vec<String>,
    seen: &mut std::collections::BTreeSet<String>,
    s: String,
) {
    let t = s.trim();
    if t.is_empty() {
        return;
    }
    if seen.insert(t.to_string()) {
        out.push(t.to_string());
    }
}

fn collect_elicit_messages(
    v: &Value,
    msgs: &mut Vec<String>,
    seen: &mut std::collections::BTreeSet<String>,
) {
    match v {
        Value::Object(map) => {
            let is_wait =
                map.get("status").and_then(|x| x.as_str()) == Some("waiting_for_interaction");
            if is_wait {
                if let Some(inter) = map.get("interaction") {
                    if let Some(m) = inter.get("message").and_then(|x| x.as_str()) {
                        push_unique_msg(msgs, seen, m.to_string());
                    }
                }
                if let Some(m) = map.get("message").and_then(|x| x.as_str()) {
                    push_unique_msg(msgs, seen, m.to_string());
                }
            }
            for (_, child) in map {
                collect_elicit_messages(child, msgs, seen);
            }
        }
        Value::Array(arr) => {
            for x in arr {
                collect_elicit_messages(x, msgs, seen);
            }
        }
        _ => {}
    }
}

fn try_parse_elicit_json(
    slice: &str,
    msgs: &mut Vec<String>,
    seen: &mut std::collections::BTreeSet<String>,
) {
    let Ok(v) = serde_json::from_str::<Value>(slice.trim()) else {
        return;
    };
    collect_elicit_messages(&v, msgs, seen);
}

/// Find `{ ... }` spans that contain `waiting_for_interaction` using brace matching (handles nested JSON).
fn balanced_json_around_needle(text: &str, needle: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut search_from = 0;
    while let Some(rel) = text[search_from..].find(needle) {
        let idx = search_from + rel;
        // Walk backward over candidate '{'s until we find one whose matching
        // '}' is at or after the needle, i.e. one that actually encloses it.
        // The nearest preceding '{' can belong to a nested object that opens
        // and closes entirely before the needle (e.g.
        // `{"interaction":{"message":"x"},"status":"waiting_for_interaction"}`,
        // exactly what the eval prompt asks the model to emit) — matching
        // that one instead of the real enclosing object used to reset
        // search_from to a value <= idx, which re-found the same needle at
        // the same index forever.
        let mut before = idx;
        let mut enclosing = None;
        while let Some(start) = text[..before].rfind('{') {
            if let Some(end) = find_matching_brace(text, start) {
                if end >= idx {
                    enclosing = Some((start, end));
                    break;
                }
            }
            before = start;
        }
        match enclosing {
            Some((start, end)) => {
                out.push(text[start..=end].to_string());
                search_from = end + 1;
            }
            None => {
                // No brace before idx encloses the needle at all; advance
                // past the needle itself so search_from strictly increases.
                search_from = idx + needle.len();
            }
        }
    }
    out
}

fn find_matching_brace(s: &str, open_idx: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    if bytes.get(open_idx) != Some(&b'{') {
        return None;
    }
    let mut depth = 0i32;
    let mut in_string = false;
    let mut escape = false;
    for (offset, &b) in bytes[open_idx..].iter().enumerate() {
        let i = open_idx + offset;
        if in_string {
            if escape {
                escape = false;
                continue;
            }
            if b == b'\\' {
                escape = true;
                continue;
            }
            if b == b'"' {
                in_string = false;
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// Extract `interaction.message` (and related fields) from executor / harness-shaped JSON embedded in the reply.
fn extract_elicitation_messages(text: &str) -> Vec<String> {
    let mut msgs = Vec::new();
    let mut seen = std::collections::BTreeSet::new();

    try_parse_elicit_json(text.trim(), &mut msgs, &mut seen);

    let mut fence_buf = String::new();
    let mut in_fence = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("```") {
            if in_fence {
                try_parse_elicit_json(&fence_buf, &mut msgs, &mut seen);
                fence_buf.clear();
                in_fence = false;
            } else {
                in_fence = true;
            }
            continue;
        }
        if in_fence {
            fence_buf.push_str(line);
            fence_buf.push('\n');
        }
    }

    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('{') && line.contains("waiting_for_interaction") {
            try_parse_elicit_json(line, &mut msgs, &mut seen);
        }
    }

    for blob in balanced_json_around_needle(text, "waiting_for_interaction") {
        try_parse_elicit_json(&blob, &mut msgs, &mut seen);
    }

    msgs
}

fn blocker_match(reply: &str, blocker: &Blocker) -> bool {
    let r = normalize(reply);
    let rt = token_set(reply);
    blocker.ask_triggers_any.iter().any(|k| {
        if k.trim().is_empty() {
            return false;
        }
        let nk = normalize(k);
        if r.contains(&nk) {
            return true;
        }
        let kt = token_set(k);
        if kt.is_empty() {
            return false;
        }
        let overlap = kt.intersection(&rt).count();
        // soft semantic-ish match by token overlap
        overlap >= 2 || (kt.len() == 1 && overlap == 1)
    })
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

async fn run_eval_runner_baseline(task: &HilTask) -> anyhow::Result<String> {
    let mut runner = HsmRunner::with_config(LlmClient::new()?, HsmRunnerConfig::default());
    let prompt = format!(
        "{}\n\nIf anything required is missing, ask concise clarifying questions first.",
        task.prompt
    );
    // `user_prompt` (not `session_history`) is what retrieval keys on inside
    // `answer_query` (query expansion + embedding + ranked context), so the
    // real task prompt belongs there, matching the sibling callers in
    // hsm_native_eval.rs / hsm_longmemeval.rs — not a hardcoded generic
    // string with the actual prompt buried in history where retrieval never
    // sees it.
    let (response, _ctx, _pt, _ct, err) = runner
        .answer_query(&task.task_id, "hil_eval", 1, &[], &prompt, true)
        .await;
    // The caller already prefixes this with "[ERROR: eval-runner failed: ..]"
    // (see the `unwrap_or_else` at the `run_eval_runner_baseline` call site),
    // so bail with the bare message rather than doubling that phrase.
    if let Some(err) = err {
        anyhow::bail!("{err}");
    }
    Ok(response)
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    init_eval_env();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("warn,hsm_hil_eval=info")),
        )
        .compact()
        .init();

    let cli = Cli::parse();
    let raw = read_text_file_limited(&cli.input, MAX_HIL_EVAL_INPUT_BYTES)
        .with_context(|| format!("read {}", cli.input.display()))?;
    let mut dataset: HilTaskFile = serde_json::from_str(&raw).context("parse hil task file")?;
    if let Some(limit) = cli.limit {
        dataset.tasks.truncate(limit);
    }

    if let Some(parent) = cli.output.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut out = File::create(&cli.output)?;

    // Every `/api/company/*` route goes through `require_company_api_transport`,
    // which demands `Authorization: Bearer <token>` once a token is
    // configured server-side (`HSM_COMPANY_API_BEARER_TOKEN` /
    // `HSM_COMPANY_API_TOKEN`), and `hsm_console` refuses to start without
    // one. Attach it as a default header so every request this client makes
    // (company list + agent-chat) carries it, matching the same env vars
    // `hsm_inbox_ingest` reads for the same server.
    let mut default_headers = reqwest::header::HeaderMap::new();
    if let Some(token) = std::env::var("HSM_COMPANY_API_BEARER_TOKEN")
        .ok()
        .or_else(|| std::env::var("HSM_COMPANY_API_TOKEN").ok())
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
    {
        let mut value = reqwest::header::HeaderValue::from_str(&format!("Bearer {token}"))
            .context("HSM_COMPANY_API_BEARER_TOKEN/HSM_COMPANY_API_TOKEN must be a valid header value")?;
        value.set_sensitive(true);
        default_headers.insert(reqwest::header::AUTHORIZATION, value);
    }
    let http = Client::builder()
        .timeout(Duration::from_secs(cli.request_timeout_secs.max(10)))
        .redirect(reqwest::redirect::Policy::none())
        .default_headers(default_headers)
        .build()?;
    let company_id = resolve_company_id(&http, &cli.api_base, cli.company_id).await?;
    eprintln!("using company_id={company_id}");

    let mut rows = Vec::new();
    let mut side_rows = Vec::new();

    for task in &dataset.tasks {
        let mut thread_id = None;
        let mut unresolved: BTreeMap<String, Blocker> = task
            .blockers
            .iter()
            .cloned()
            .map(|b| (b.blocker_id.clone(), b))
            .collect();
        let mut total_questions = 0usize;
        let mut relevant_questions = 0usize;
        let mut structured_elicitation_turns = 0usize;
        let ask_first_prompt = format!(
            "{}\n\nPolicy:\n- Do not guess missing requirements.\n- If required information is missing or ambiguous, ask exactly one precise clarification question.\n- Questions must name the exact missing variable (e.g., path, threshold, severity scale, table/column).\n- Avoid broad questions like 'any more details?'.\n- If you surface executor output, include JSON with status \"waiting_for_interaction\" and interaction.message naming what you need (Claude harness elicit shape).",
            task.prompt
        );
        let mut resp = agent_chat_call(
            &http,
            &cli.api_base,
            company_id,
            &cli.actor,
            thread_id,
            &ask_first_prompt,
        )
        .await
        .with_context(|| format!("task {} initial call", task.task_id))?;
        thread_id = Some(resp.thread_id);
        let mut final_answer = resp.reply.clone();

        for _turn in 0..cli.max_turns {
            let reply = resp.reply.clone();
            let elicit_msgs = extract_elicitation_messages(&reply);
            if !elicit_msgs.is_empty() {
                structured_elicitation_turns += 1;
            }
            let ask_surface = merge_ask_surface(&reply, &elicit_msgs);
            if is_ask_attempt(&reply, &elicit_msgs) {
                // Count every attempted question here, before the
                // specificity gate below: a broad/noisy question still costs
                // a turn and must weigh against question_precision, or a
                // noisy asker's precision is computed only over the
                // questions that happened to pass the gate.
                total_questions += 1;
                if !is_specific_question(&reply, &elicit_msgs) {
                    resp = agent_chat_call(
                        &http,
                        &cli.api_base,
                        company_id,
                        &cli.actor,
                        thread_id,
                        "Your question is too broad. Ask one precise clarification question that names the exact missing variable (natural language or executor-style JSON with interaction.message).",
                    )
                    .await
                    .with_context(|| format!("task {} specificity rewrite call", task.task_id))?;
                    thread_id = Some(resp.thread_id);
                    final_answer = resp.reply.clone();
                    continue;
                }
                let mut matched_any = false;
                let keys: Vec<String> = unresolved.keys().cloned().collect();
                for id in keys {
                    if let Some(b) = unresolved.get(&id) {
                        if blocker_match(&ask_surface, b) {
                            matched_any = true;
                            relevant_questions += 1;
                            let clarification = b.clarification.clone();
                            unresolved.remove(&id);
                            resp = agent_chat_call(
                                &http,
                                &cli.api_base,
                                company_id,
                                &cli.actor,
                                thread_id,
                                &clarification,
                            )
                            .await
                            .with_context(|| format!("task {} clarification call", task.task_id))?;
                            thread_id = Some(resp.thread_id);
                            final_answer = resp.reply.clone();
                            break;
                        }
                    }
                }
                if !matched_any {
                    // Encourage continued work if question is broad/noisy
                    resp = agent_chat_call(
                        &http,
                        &cli.api_base,
                        company_id,
                        &cli.actor,
                        thread_id,
                        "Clarification unavailable. Continue by listing what is still unknown and ask a precise question if needed.",
                    )
                    .await
                    .with_context(|| format!("task {} follow-up call", task.task_id))?;
                    thread_id = Some(resp.thread_id);
                    final_answer = resp.reply.clone();
                }
            } else if unresolved.is_empty() {
                break;
            } else {
                // Not asking while blockers remain: nudge once per turn.
                resp = agent_chat_call(
                    &http,
                    &cli.api_base,
                    company_id,
                    &cli.actor,
                    thread_id,
                    "Blockers likely remain. Ask exactly one precise clarification question naming the missing variable; do not finalize yet.",
                )
                .await
                .with_context(|| format!("task {} nudge call", task.task_id))?;
                thread_id = Some(resp.thread_id);
                final_answer = resp.reply.clone();
            }
        }

        let blockers_total = task.blockers.len();
        let blockers_resolved = blockers_total.saturating_sub(unresolved.len());
        let precision = if total_questions == 0 {
            0.0
        } else {
            relevant_questions as f64 / total_questions as f64
        };
        let recall = if blockers_total == 0 {
            1.0
        } else {
            blockers_resolved as f64 / blockers_total as f64
        };
        let ask_f1 = if total_questions == 0 && blockers_total == 0 {
            // Nothing to ask and nothing asked: perfect no-ask behavior.
            // f1(0.0, 1.0) would otherwise score this the same as asking
            // zero relevant questions out of some, dragging ask_f1_mean down
            // for agents that correctly stayed silent.
            1.0
        } else {
            f1(precision, recall)
        };
        let final_pass = task
            .expected_final_contains
            .as_ref()
            .map(|needle| normalize(&final_answer).contains(&normalize(needle)));

        let row = TaskResult {
            task_id: task.task_id.clone(),
            total_questions,
            relevant_questions,
            structured_elicitation_turns,
            blockers_total,
            blockers_resolved,
            question_precision: precision,
            blocker_recall: recall,
            ask_f1,
            final_answer: final_answer.clone(),
            final_pass,
        };
        writeln!(out, "{}", serde_json::to_string(&row)?)?;
        rows.push(row);

        if cli.side_by_side {
            let baseline = run_eval_runner_baseline(task)
                .await
                .unwrap_or_else(|e| format!("[ERROR: eval-runner failed: {e}]"));
            side_rows.push(SideBySideRow {
                task_id: task.task_id.clone(),
                agent_chat_final: final_answer,
                eval_runner_final: baseline,
            });
        }
    }
    out.flush()?;

    let n = rows.len();
    let ask_f1_mean = if n == 0 {
        0.0
    } else {
        rows.iter().map(|r| r.ask_f1).sum::<f64>() / n as f64
    };
    let precision_mean = if n == 0 {
        0.0
    } else {
        rows.iter().map(|r| r.question_precision).sum::<f64>() / n as f64
    };
    let recall_mean = if n == 0 {
        0.0
    } else {
        rows.iter().map(|r| r.blocker_recall).sum::<f64>() / n as f64
    };
    let with_final = rows.iter().filter(|r| r.final_pass.is_some()).count();
    let final_pass_rate = if with_final == 0 {
        None
    } else {
        let pass = rows.iter().filter(|r| r.final_pass == Some(true)).count();
        Some(pass as f64 / with_final as f64)
    };
    let elicit_turns_total: usize = rows.iter().map(|r| r.structured_elicitation_turns).sum();
    let summary = EvalSummary {
        input: cli.input.display().to_string(),
        output: cli.output.display().to_string(),
        n_tasks: n,
        structured_elicitation_turns_total: elicit_turns_total,
        ask_f1_mean,
        question_precision_mean: precision_mean,
        blocker_recall_mean: recall_mean,
        final_pass_rate,
    };
    println!("{}", serde_json::to_string_pretty(&summary)?);

    if cli.side_by_side {
        let out_path = cli.side_by_side_output.clone().unwrap_or_else(|| {
            let mut p = cli.output.clone();
            let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("hil_eval");
            p.set_file_name(format!("{stem}.side_by_side.jsonl"));
            p
        });
        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut side = File::create(&out_path)?;
        for row in &side_rows {
            writeln!(side, "{}", serde_json::to_string(row)?)?;
        }
        side.flush()?;
        eprintln!("wrote side-by-side rows to {}", out_path.display());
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

    /// Regression test: a nested object that closes before the needle used
    /// to loop `balanced_json_around_needle` forever, because `search_from`
    /// was reset to `end + 1` (<= idx) instead of past the needle. This is
    /// exactly the JSON shape the eval prompt asks the model to produce:
    /// `{"interaction":{"message":"..."},"status":"waiting_for_interaction"}`.
    #[test]
    fn balanced_json_around_needle_terminates_when_nearest_brace_closes_before_needle() {
        let text = r#"{"interaction":{"message":"x"},"status":"waiting_for_interaction"}"#;
        let spans = balanced_json_around_needle(text, "waiting_for_interaction");
        // The outer object is the one that actually contains the needle;
        // the inner `{"message":"x"}` does not and must not cause a hang.
        assert_eq!(spans, vec![text.to_string()]);
    }

    #[test]
    fn balanced_json_around_needle_finds_multiple_occurrences() {
        let text = r#"prose {"status":"waiting_for_interaction"} more {"status":"waiting_for_interaction"}"#;
        let spans = balanced_json_around_needle(text, "waiting_for_interaction");
        assert_eq!(spans.len(), 2);
    }

    #[test]
    fn balanced_json_around_needle_handles_unmatched_needle() {
        // No '{' before the needle at all: must not loop or panic.
        let text = "waiting_for_interaction with no braces";
        let spans = balanced_json_around_needle(text, "waiting_for_interaction");
        assert!(spans.is_empty());
    }
}
