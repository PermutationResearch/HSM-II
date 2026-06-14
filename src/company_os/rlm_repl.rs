//! RLM REPL execution path for `execute-worker` — LLM writes TypeScript, the executor
//! sandbox runs it with host-injected `tools.call()` (Company OS bridge), results stay in
//! session variables instead of a ReAct tool-use chat loop.

use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::console::ConsoleState;
use crate::llm::client::{LlmClient, LlmRequest, Message};

use super::execution_log;
use super::{post_task_run_telemetry, PostRunTelemetryBody};
use axum::extract::{Path, State};
use axum::Json;

fn executor_base_url() -> String {
    std::env::var("HSM_EXECUTOR_URL")
        .unwrap_or_else(|_| "http://127.0.0.1:3849".to_string())
        .trim_end_matches('/')
        .to_string()
}

fn console_base_url() -> String {
    std::env::var("HSM_COMPANY_API_BASE")
        .ok()
        .or_else(|| std::env::var("HSM_API_URL").ok())
        .or_else(|| std::env::var("HSM_CONSOLE_URL").ok())
        .unwrap_or_else(|| "http://127.0.0.1:3847".to_string())
        .trim_end_matches('/')
        .to_string()
}

fn company_bearer() -> Option<String> {
    std::env::var("HSM_COMPANY_API_BEARER")
        .ok()
        .or_else(|| std::env::var("HSM_COMPANY_API_BEARER_TOKEN").ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub async fn executor_reachable() -> bool {
    let base = executor_base_url();
    let client = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(2))
        .build()
    {
        Ok(c) => c,
        Err(_) => return false,
    };
    client
        .get(format!("{base}/health"))
        .send()
        .await
        .map(|r| r.status().is_success())
        .unwrap_or(false)
}

/// Resolve backend for execute-worker: `rlm_repl` | `native_hermes` (HSM-II native ReAct loop).
pub fn resolve_execute_worker_backend(
    body_backend: Option<&str>,
    base_task: &str,
    operator_meta: bool,
    operator_planning: bool,
    ralph_max: u8,
) -> &'static str {
    if operator_meta || operator_planning {
        return "thin_react";
    }
    if ralph_max > 0 {
        return "native_hermes";
    }
    if crate::worker_intent::is_thin_execute_worker_task(base_task) {
        return "native_hermes";
    }
    if let Some(b) = body_backend
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase())
    {
        return match b.as_str() {
            "rlm_repl" | "rlm" | "repl" => "rlm_repl",
            "react" | "hermes" | "native_hermes" | "native" => "native_hermes",
            // smol_code runs in Company Console (Python → rlm-tools), not in this handler.
            "smol_code" | "smol" | "code_agent" => "native_hermes",
            _ => "rlm_repl",
        };
    }
    if let Ok(env) = std::env::var("HSM_EXECUTE_WORKER_BACKEND") {
        let t = env.trim().to_ascii_lowercase();
        if t == "react" || t == "hermes" || t == "native_hermes" {
            return "native_hermes";
        }
        if t == "smol_code" || t == "smol" || t == "code_agent" {
            return "native_hermes";
        }
        if t == "rlm_repl" || t == "rlm" {
            return "rlm_repl";
        }
    }
    "native_hermes"
}

pub struct RlmWorkerRun {
    pub run_status: String,
    pub tool_calls: i32,
    pub log_append: String,
    pub agent_reply: Option<String>,
}

pub async fn run_execute_worker_rlm(
    _st: &ConsoleState,
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    actor: &str,
    prompt_for_actor: &str,
    workspace_root: Option<String>,
    worker_lane: super::worker_lane::WorkerLane,
) -> RlmWorkerRun {
    let max_steps = super::worker_lane::rlm_max_steps(worker_lane);

    if !executor_reachable().await {
        return RlmWorkerRun {
            run_status: "error".to_string(),
            tool_calls: 0,
            log_append: "rlm_repl: executor not reachable (start services/executor or set HSM_EXECUTOR_URL)\n".to_string(),
            agent_reply: None,
        };
    }

    let mut prelude_log = String::new();
    if let Err(e) = register_company_os_executor_source(company_id, task_id).await {
        // Do not hard-fail the worker turn on source registration issues.
        // Simple execution-only prompts can still succeed without dynamic tool source updates.
        prelude_log.push_str(&format!(
            "rlm_repl: failed to register executor source (continuing): {e}\n"
        ));
    }

    let (_gw_guard, _) = match super::model_gateway::enter_company_llm_scope(
        pool,
        company_id,
        None,
        Some(task_id),
        run_id,
        None,
        Some(actor),
    )
    .await
    {
        Ok(v) => v,
        Err(e) => {
            return RlmWorkerRun {
                run_status: "error".to_string(),
                tool_calls: 0,
                log_append: format!("rlm_repl: LLM gateway blocked: {e}\n"),
                agent_reply: None,
            };
        }
    };

    let client = match LlmClient::new() {
        Ok(c) => c,
        Err(e) => {
            return RlmWorkerRun {
                run_status: "error".to_string(),
                tool_calls: 0,
                log_append: format!("rlm_repl: LlmClient init failed: {e}\n"),
                agent_reply: None,
            };
        }
    };

    let system = rlm_actor_system_prompt();
    let mut transcript = String::new();
    let mut tool_calls: i32 = 0;
    let mut successful_tool_results: i32 = 0;
    let mut log_append = prelude_log;
    let mut final_reply: Option<String> = None;
    let mut run_status = "success".to_string();
    let execution_id = format!("rlm-{task_id}-{run_id}");

    for step in 0..max_steps {
        let user_prompt = if step == 0 {
            format!(
                "{prompt_for_actor}\n\n---\nBegin. Emit EXACTLY one ```typescript``` block for step 1. \
                 Use tools.call(name, params) for Company OS / workspace tools. \
                 Store outputs in variables; do not narrate tool JSON in prose. \
                 When finishing in this step, the LAST line MUST be console.log('DONE:', summary)."
            )
        } else {
            format!(
                "REPL output from step {step}:\n```\n{transcript}\n```\n\n\
                 Emit EXACTLY one ```typescript``` block — no prose outside the fence. \
                 If the task is complete, the LAST line inside the block MUST be \
                 console.log('DONE:', '<complete operator-facing answer>'); otherwise continue with tools.call(...)."
            )
        };

        let llm_out = match complete_worker_turn(&client, system, &user_prompt).await {
            Ok(t) => t,
            Err(e) => {
                run_status = "error".to_string();
                log_append.push_str(&format!("rlm_repl LLM error step={step}: {e}\n"));
                break;
            }
        };

        let code = extract_typescript_block(&llm_out);
        if worker_lane == super::worker_lane::WorkerLane::Lite {
            let blocked = [
                "tools.call('bash",
                "tools.call(\"bash",
                "company_update_task",
            ];
            if blocked.iter().any(|b| code.contains(b)) {
                log_append.push_str(&format!(
                    "rlm_repl step={step}: lite lane blocked mutating tool in generated code\n"
                ));
                run_status = "error".to_string();
                final_reply = Some(
                    "worker_lite forbids mutating tools; re-issue as execute (worker_full)."
                        .to_string(),
                );
                break;
            }
        }
        if code.trim().is_empty() {
            log_append.push_str(&format!(
                "rlm_repl step={step}: no code block (model returned prose)\n"
            ));
            // Never surface raw chain-of-thought as the answer — only an explicit DONE:
            // summary embedded in prose, or a short instructional fallback.
            final_reply = Some(extract_done_summary(&llm_out).unwrap_or_else(|| {
                "Worker returned prose with no TypeScript snippet. Re-run with a concrete \
                 instruction; emit one ```typescript``` block whose last line is \
                 console.log('DONE:', '<operator-facing answer>')."
                    .to_string()
            }));
            break;
        }

        match run_executor_snippet(&code, &execution_id, workspace_root.as_deref()).await {
            Ok(exec) => {
                let generated_tool_calls = count_tool_calls_in_code(&code);
                let output_tool_calls = count_tool_calls_in_output(exec.output.as_deref());
                let observed_successes = count_successful_tool_results(exec.output.as_deref());
                let observed_failures = count_failed_tool_results(exec.output.as_deref());
                let step_tool_calls = generated_tool_calls.max(output_tool_calls);
                tool_calls += step_tool_calls;
                // Credit tool evidence only from explicit tools.* in generated code or
                // tool lifecycle lines in executor output — not bare executor status=success.
                // A tools.call that returns `isError: true` does NOT throw, so the snippet
                // still exits 0; only optimistically credit generated calls when no tool
                // error was observed, otherwise fall back to confirmed successes.
                if generated_tool_calls > 0 && exec.status == "success" && observed_failures == 0 {
                    successful_tool_results += generated_tool_calls.max(observed_successes);
                } else {
                    successful_tool_results += observed_successes;
                }
                execution_log::append_fire_and_forget(
                    pool,
                    task_id,
                    company_id,
                    "rlm_repl_step",
                    actor,
                    json!({
                        "step": step,
                        "status": exec.status,
                        "executionId": exec.execution_id,
                    }),
                )
                .await;
                transcript = format!(
                    "status={} exit={:?}\n{}\n",
                    exec.status,
                    exec.exit_code,
                    exec.output.as_deref().unwrap_or("")
                );
                log_append.push_str(&format!(
                    "rlm step {}: {}\n",
                    step + 1,
                    truncate(&transcript, 800)
                ));
                let output_done = exec.output.as_deref().is_some_and(|o| o.contains("DONE:"));
                if output_done {
                    if successful_tool_results <= 0 {
                        // Prevent optimistic "DONE" with no successful observable tool activity.
                        run_status = "error".to_string();
                        log_append.push_str(&format!(
                            "rlm_repl step={step}: DONE marker without successful tool evidence\n"
                        ));
                        final_reply = Some(
                            "RLM REPL rejected completion: no successful tool results observed before DONE."
                                .to_string(),
                        );
                        break;
                    }
                    // DONE + tool evidence is a successful completion even if an
                    // earlier step errored and the model recovered.
                    run_status = "success".to_string();
                    log_append.push_str(&format!("rlm_repl step={step}: terminal DONE marker\n"));
                    let raw = exec.output.unwrap_or_default();
                    final_reply = Some(finalize_rlm_reply_output(&raw));
                    break;
                }
                if exec.status == "waiting_for_interaction" {
                    run_status = "waiting".to_string();
                    final_reply = Some(format!(
                        "Waiting for operator input (executor elicitation). executionId={}",
                        exec.execution_id
                    ));
                    break;
                }
                if exec.status == "error" {
                    run_status = "error".to_string();
                }
            }
            Err(e) => {
                run_status = "error".to_string();
                log_append.push_str(&format!("rlm_repl executor error step={step}: {e}\n"));
                break;
            }
        }
    }

    if final_reply.is_none() {
        if let Some(done) = extract_done_summary(&transcript) {
            final_reply = Some(done);
        } else {
            let body = finalize_rlm_reply_output(&transcript);
            final_reply = Some(format!(
                "RLM REPL finished after {max_steps} steps without a DONE marker.\n{body}"
            ));
        }
    }

    if run_status == "success" && successful_tool_results <= 0 {
        run_status = "error".to_string();
        log_append.push_str("rlm_repl: completion rejected (no successful tool evidence)\n");
        final_reply =
            Some("RLM REPL rejected completion: no successful tool results observed.".to_string());
    }

    RlmWorkerRun {
        run_status,
        tool_calls,
        log_append,
        agent_reply: final_reply,
    }
}

fn rlm_actor_system_prompt() -> &'static str {
    "You are an RLM (Recursive Language Model) REPL actor for Company OS task execution.\n\
     OUTPUT CONTRACT (STRICT):\n\
     - EVERY turn MUST be exactly one TypeScript code block (```typescript ... ```). \
       INVALID: prose-only replies, analysis outside the fence, or chain-of-thought text — \
       those turns are discarded.\n\
     - Reason silently. The REPL only sees the code you emit and its stdout.\n\
     TOOLS:\n\
     - Use global `tools.search`, `tools.describe.tool`, `tools.call` — results return to the REPL; \
       assign them to variables (e.g. const tasks = await tools.call('company_list_tasks', {})).\n\
     - You MUST execute at least one successful `tools.call(...)` before finishing.\n\
     - Do NOT simulate tool output in comments; always call tools for real evidence.\n\
     - Prefer company_* tools for ledger/memory; use bash/read/grep for the workspace.\n\
     FINISHING (MANDATORY):\n\
     - When the task is complete, the LAST line inside the final ```typescript``` block MUST be \
       `console.log('DONE:', summary);` where `summary` is the COMPLETE operator-facing answer \
       (results, lists, verdicts) — NOT your reasoning about what you might do.\n\
     - Put the full answer inside the summary string; do not print anything after the DONE line.\n\
     - The operator UI extracts only the text after the last `DONE:` marker."
}

async fn complete_worker_turn(
    client: &LlmClient,
    system: &str,
    user_prompt: &str,
) -> anyhow::Result<String> {
    let model = resolve_worker_llm_model(client.default_model());
    let response = client
        .chat(LlmRequest {
            model,
            messages: vec![Message::system(system), Message::user(user_prompt)],
            ..Default::default()
        })
        .await?;
    Ok(response.content)
}

fn env_truthy(key: &str) -> bool {
    std::env::var(key)
        .ok()
        .map(|v| {
            let v = v.trim();
            v == "1" || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("yes")
        })
        .unwrap_or(false)
}

/// Resolve the worker LLM for the RLM REPL loop.
///
/// Precedence:
/// 1. `HSM_WORKER_LLM_MODEL` — explicit override (any provider/tag).
/// 2. `HSM_WORKER_PREFER_OLLAMA` — local Ollama tag (`OLLAMA_MODEL` / fallback).
/// 3. Default model is OpenRouter `:free` →
///    - `HSM_WORKER_ALLOW_FREE` keeps the free model (testable with no credits),
///      preferring `HSM_WORKER_FREE_OPENROUTER_MODEL` when set for code quality.
///    - otherwise upgrade to `HSM_WORKER_STRONG_OPENROUTER_MODEL` or `openai/gpt-4o-mini`.
/// 4. Otherwise use the default model verbatim.
fn resolve_worker_llm_model(default_model: &str) -> String {
    if let Ok(m) = std::env::var("HSM_WORKER_LLM_MODEL") {
        let t = m.trim();
        if !t.is_empty() {
            return t.to_string();
        }
    }
    if env_truthy("HSM_WORKER_PREFER_OLLAMA") {
        return crate::ollama_client::resolve_model_from_env("qwen3.5:4b");
    }
    let t = default_model.trim();
    if t.contains(":free") {
        // Free-model testing path: keep a free OpenRouter model so the worker
        // runs end-to-end with zero credits. A dedicated coding-capable free
        // model can be pinned via HSM_WORKER_FREE_OPENROUTER_MODEL.
        if env_truthy("HSM_WORKER_ALLOW_FREE") {
            if let Ok(m) = std::env::var("HSM_WORKER_FREE_OPENROUTER_MODEL") {
                let free = m.trim();
                if !free.is_empty() {
                    return free.to_string();
                }
            }
            return t.to_string();
        }
        if let Ok(m) = std::env::var("HSM_WORKER_STRONG_OPENROUTER_MODEL") {
            let strong = m.trim();
            if !strong.is_empty() {
                return strong.to_string();
            }
        }
        return "openai/gpt-4o-mini".to_string();
    }
    t.to_string()
}

fn extract_typescript_block(text: &str) -> String {
    for marker in ["```typescript", "```ts", "```javascript", "```js", "```"] {
        if let Some(start) = text.find(marker) {
            let rest = &text[start + marker.len()..];
            if let Some(end) = rest.find("```") {
                return rest[..end].trim().to_string();
            }
        }
    }
    text.trim().to_string()
}

struct ExecutorRunResult {
    status: String,
    execution_id: String,
    output: Option<String>,
    exit_code: Option<i32>,
}

/// Wrap a generated snippet in an async IIFE so `await tools.call(...)` runs
/// without top-level await. The local executor transpiles to CommonJS via
/// tsx/esbuild, where top-level await is a hard transform error; the IIFE
/// sidesteps that and surfaces rejected promises as a readable failure.
/// Snippets that declare their own ES module boundary (`import`/`export`) are
/// left untouched so module semantics are preserved.
fn wrap_repl_snippet(code: &str) -> String {
    let has_module_syntax = code.lines().any(|line| {
        let t = line.trim_start();
        t.starts_with("import ")
            || t.starts_with("import{")
            || t.starts_with("export ")
            || t.starts_with("export{")
            || t.starts_with("export default")
    });
    if has_module_syntax {
        return code.to_string();
    }
    format!(
        ";(async () => {{\n{code}\n}})().catch((err) => {{\n  if (err && err.name === 'ElicitationNeeded') {{ throw err; }}\n  process.stderr.write(String(err && err.stack ? err.stack : err) + '\\n');\n  process.exitCode = 1;\n}});\n"
    )
}

async fn run_executor_snippet(
    code: &str,
    execution_id: &str,
    cwd: Option<&str>,
) -> anyhow::Result<ExecutorRunResult> {
    let base = executor_base_url();
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(120))
        .build()?;
    let wrapped = wrap_repl_snippet(code);
    let mut body = json!({
        "code": wrapped,
        "executionId": execution_id,
        "timeout": 90_000,
    });
    if let Some(c) = cwd {
        body["cwd"] = json!(c);
    }
    let res = client
        .post(format!("{base}/execute"))
        .json(&body)
        .send()
        .await?
        .error_for_status()?;
    let v: Value = res.json().await?;
    Ok(ExecutorRunResult {
        status: v
            .get("status")
            .and_then(|x| x.as_str())
            .unwrap_or("error")
            .to_string(),
        execution_id: v
            .get("executionId")
            .and_then(|x| x.as_str())
            .unwrap_or(execution_id)
            .to_string(),
        output: v
            .get("output")
            .and_then(|x| x.as_str())
            .map(|s| s.to_string()),
        exit_code: v.get("exitCode").and_then(|x| x.as_i64()).map(|n| n as i32),
    })
}

async fn register_company_os_executor_source(
    company_id: Uuid,
    task_id: Uuid,
) -> anyhow::Result<()> {
    let base = executor_base_url();
    let console = console_base_url();
    let endpoint =
        format!("{console}/api/company/companies/{company_id}/tasks/{task_id}/rlm-tools");
    let mut headers = serde_json::Map::new();
    if let Some(token) = company_bearer() {
        headers.insert(
            "Authorization".to_string(),
            Value::String(format!("Bearer {token}")),
        );
    }
    let source = json!({
        "name": "company_os",
        "type": "mcp",
        "endpoint": endpoint,
        "description": "Company OS tools (execute-worker RLM REPL)",
        "headers": Value::Object(headers),
        "enabled": true,
    });
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .build()?;
    client
        .post(format!("{base}/sources"))
        .json(&source)
        .send()
        .await?
        .error_for_status()?;
    Ok(())
}

fn count_tool_calls_in_output(output: Option<&str>) -> i32 {
    let Some(o) = output else {
        return 0;
    };
    o.matches("tool started")
        .count()
        .saturating_add(o.matches("tools.call").count())
        .min(50) as i32
}

fn count_tool_calls_in_code(code: &str) -> i32 {
    code.matches("tools.call(")
        .count()
        .saturating_add(code.matches("tools.search(").count())
        .saturating_add(code.matches("tools.describe(").count())
        .saturating_add(code.matches("tools.describe.tool(").count())
        .min(50) as i32
}

fn count_successful_tool_results(output: Option<&str>) -> i32 {
    let Some(o) = output else {
        return 0;
    };
    // Company OS tool bridge returns JSON-RPC results with `isError: false` on
    // success; also accept harness log lines for backward compatibility.
    let normalized = o.replace(' ', "");
    normalized
        .matches("isError:false")
        .count()
        .saturating_add(normalized.matches("\"isError\":false").count())
        .saturating_add(o.matches("tool completed").count())
        .saturating_add(o.matches("tool completion").count())
        .min(50) as i32
}

/// Count tool calls whose JSON-RPC result reported `isError: true`. Used to
/// avoid optimistically crediting a tools.call that resolved with an error
/// (which does not throw, so the executor still exits 0).
fn count_failed_tool_results(output: Option<&str>) -> i32 {
    let Some(o) = output else {
        return 0;
    };
    let normalized = o.replace(' ', "");
    normalized
        .matches("isError:true")
        .count()
        .saturating_add(normalized.matches("\"isError\":true").count())
        .min(50) as i32
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    format!("{}…", s.chars().take(max).collect::<String>())
}

/// Max chars for operator-visible reply when no `DONE:` marker is present.
const RLM_REPLY_MAX_CHARS: usize = 12_000;

/// Prefer text after the last `DONE:` marker; otherwise return trimmed executor output
/// with a conservative reasoning-preamble strip and a hard cap.
fn finalize_rlm_reply_output(raw: &str) -> String {
    if let Some(done) = extract_done_summary(raw) {
        return done;
    }
    let cleaned = strip_reasoning_preamble(raw.trim());
    let text = cleaned.trim();
    if text.is_empty() {
        return String::new();
    }
    if text.chars().count() > RLM_REPLY_MAX_CHARS {
        truncate(text, RLM_REPLY_MAX_CHARS)
    } else {
        text.to_string()
    }
}

/// Extract the operator-facing answer that follows the last `DONE:` marker.
///
/// The RLM actor contract is to end with `console.log('DONE:', summary)`, so the
/// stdout contains `DONE: <summary>`. We take everything after the final marker
/// (stripping the leading quote/comma artifacts from `console.log`) and drop any
/// trailing executor status line. Returns `None` when no marker is present.
fn extract_done_summary(output: &str) -> Option<String> {
    // `to_ascii_uppercase` preserves byte length (non-ASCII bytes pass through),
    // so byte indices into the uppercased copy align with `output`.
    let upper = output.to_ascii_uppercase();
    let idx = upper.rfind("DONE:")?;
    let after = &output[idx + "DONE:".len()..];
    let cleaned = after
        .trim()
        .trim_start_matches(['\'', '"', ',', ' '])
        .trim();
    // Defensive: stop at a trailing executor status echo if one leaked in.
    let cleaned = cleaned.split("\nstatus=").next().unwrap_or(cleaned).trim();
    // Drop a matching trailing quote from `console.log('DONE:', 'answer')` echoes.
    let cleaned = cleaned.trim_end_matches(['\'', '"', ' ']).trim();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned.to_string())
    }
}

/// Strip leading chain-of-thought / analysis lines that reasoning models leak
/// before the real answer. Conservative: only drops leading lines that start
/// with planning cues, and never returns empty (falls back to the input).
fn strip_reasoning_preamble(text: &str) -> String {
    const CUES: &[&str] = &[
        "we need to",
        "we should",
        "we have",
        "we can",
        "we see",
        "let's",
        "let us",
        "let me",
        "i need to",
        "i should",
        "i'll",
        "i will",
        "first,",
        "okay,",
        "ok,",
        "so,",
        "now,",
        "the user",
        "it might",
        "it looks like",
        "it seems",
        "actually",
        "however,",
        "probably",
        "maybe ",
        "analysis:",
        "reasoning:",
        "thinking:",
        "plan:",
    ];
    let t = text.trim();
    if t.is_empty() {
        return t.to_string();
    }
    let lines: Vec<&str> = t.lines().collect();
    let mut start = 0usize;
    while start < lines.len() {
        let l = lines[start].trim().to_ascii_lowercase();
        if l.is_empty() {
            start += 1;
            continue;
        }
        if CUES.iter().any(|c| l.starts_with(c)) {
            start += 1;
            continue;
        }
        break;
    }
    let kept = lines[start..].join("\n").trim().to_string();
    if kept.is_empty() {
        t.to_string()
    } else {
        kept
    }
}

/// Finish telemetry + agent_runs after RLM path (shared with native worker tail).
pub async fn finalize_rlm_worker_run(
    st: ConsoleState,
    pool: PgPool,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    actor: &str,
    outcome: RlmWorkerRun,
) {
    let _ = post_task_run_telemetry(
        State(st.clone()),
        Path(task_id),
        Json(PostRunTelemetryBody {
            run_status: Some(outcome.run_status.clone()),
            tool_calls: Some(outcome.tool_calls),
            log_append: Some(outcome.log_append),
            clear_log: Some(false),
        }),
    )
    .await;

    let summary = outcome
        .agent_reply
        .as_deref()
        .map(finalize_rlm_reply_output)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "(no reply)".to_string());
    let summary: String = if summary.chars().count() > RLM_REPLY_MAX_CHARS {
        truncate(&summary, RLM_REPLY_MAX_CHARS)
    } else {
        summary
    };
    let status = if outcome.run_status == "success" {
        "success"
    } else if outcome.run_status == "waiting" {
        "running"
    } else {
        "error"
    };
    let _ = sqlx::query(
        "UPDATE agent_runs SET status = $2, summary = $3, finished_at = now() WHERE id = $1",
    )
    .bind(run_id)
    .bind(status)
    .bind(summary)
    .execute(&pool)
    .await;

    execution_log::append_fire_and_forget(
        &pool,
        task_id,
        company_id,
        "execution_complete",
        actor,
        json!({ "backend": "rlm_repl", "run_id": run_id }),
    )
    .await;

    if outcome.run_status == "success" {
        let _ = sqlx::query(
            "UPDATE tasks SET state = 'open', updated_at = now() WHERE id = $1 AND state = 'in_progress'",
        )
        .bind(task_id)
        .execute(&pool)
        .await;
    }
}

#[cfg(test)]
mod answer_extraction_tests {
    use super::{extract_done_summary, finalize_rlm_reply_output, strip_reasoning_preamble};

    #[test]
    fn extracts_text_after_last_done_marker() {
        let out =
            "rlm step 1: fetched tasks\nDONE: This week: ship the auth fix and review PR #42.";
        assert_eq!(
            extract_done_summary(out).as_deref(),
            Some("This week: ship the auth fix and review PR #42.")
        );
    }

    #[test]
    fn done_marker_strips_console_log_quote_artifacts() {
        // console.log('DONE:', summary) can echo as: DONE: 'the answer'
        let out = "DONE: 'Three tasks are due: A, B, C.'";
        assert_eq!(
            extract_done_summary(out).as_deref(),
            Some("Three tasks are due: A, B, C.")
        );
    }

    #[test]
    fn uses_last_done_when_multiple_present() {
        let out = "DONE: draft\nmore work\nDONE: final answer";
        assert_eq!(extract_done_summary(out).as_deref(), Some("final answer"));
    }

    #[test]
    fn no_done_marker_returns_none() {
        assert_eq!(extract_done_summary("just some reasoning, no marker"), None);
    }

    #[test]
    fn finalize_prefers_done_over_full_output() {
        let raw = "tools.call noise\nDONE: Weekly priorities: auth fix, PR review.";
        assert_eq!(
            finalize_rlm_reply_output(raw),
            "Weekly priorities: auth fix, PR review."
        );
    }

    #[test]
    fn finalize_without_done_returns_trimmed_body() {
        let raw = "  executor stderr only  ";
        assert_eq!(finalize_rlm_reply_output(raw), "executor stderr only");
    }

    #[test]
    fn finalize_without_done_strips_reasoning_preamble() {
        let raw = "We need to inspect the tool output.\n\
                   I should summarize only the result.\n\
                   The build passed and the smoke test completed.";
        assert_eq!(
            finalize_rlm_reply_output(raw),
            "The build passed and the smoke test completed."
        );
    }

    #[test]
    fn strips_leading_reasoning_lines() {
        let raw = "We have the task list from company_list_tasks.\n\
                   We need to examine it more fully.\n\
                   This week you must finish the migration and ship the release.";
        assert_eq!(
            strip_reasoning_preamble(raw),
            "This week you must finish the migration and ship the release."
        );
    }

    #[test]
    fn reasoning_strip_never_returns_empty() {
        let raw = "We need to think.\nLet's see.";
        // All lines look like reasoning → fall back to the original text.
        assert_eq!(strip_reasoning_preamble(raw), raw);
    }
}
