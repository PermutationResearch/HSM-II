//! RLM REPL execution path for `execute-worker` — LLM writes TypeScript, the executor
//! sandbox runs it with host-injected `tools.call()` (Company OS bridge), results stay in
//! session variables instead of a ReAct tool-use chat loop.

use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::console::ConsoleState;
use crate::llm::LlmClient;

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

/// Resolve backend for execute-worker: `rlm_repl` | `native_hermes` (ReAct agent loop).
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
            _ => "rlm_repl",
        };
    }
    if let Ok(env) = std::env::var("HSM_EXECUTE_WORKER_BACKEND") {
        let t = env.trim().to_ascii_lowercase();
        if t == "react" || t == "hermes" || t == "native_hermes" {
            return "native_hermes";
        }
        if t == "rlm_repl" || t == "rlm" {
            return "rlm_repl";
        }
    }
    "rlm_repl"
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
) -> RlmWorkerRun {
    let max_steps = std::env::var("HSM_RLM_REPL_MAX_STEPS")
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|n| *n > 0 && *n <= 30)
        .unwrap_or(12);

    if !executor_reachable().await {
        return RlmWorkerRun {
            run_status: "error".to_string(),
            tool_calls: 0,
            log_append: "rlm_repl: executor not reachable (start services/executor or set HSM_EXECUTOR_URL)\n".to_string(),
            agent_reply: None,
        };
    }

    if let Err(e) = register_company_os_executor_source(company_id, task_id).await {
        return RlmWorkerRun {
            run_status: "error".to_string(),
            tool_calls: 0,
            log_append: format!("rlm_repl: failed to register executor source: {e}\n"),
            agent_reply: None,
        };
    }

    let (_gw_guard, _) = match super::model_gateway::enter_company_llm_scope(
        pool,
        company_id,
        None,
        Some(task_id),
        run_id,
        None,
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
    let mut log_append = String::new();
    let mut final_reply: Option<String> = None;
    let mut run_status = "success".to_string();
    let execution_id = format!("rlm-{task_id}-{run_id}");

    for step in 0..max_steps {
        let user_prompt = if step == 0 {
            format!(
                "{prompt_for_actor}\n\n---\nBegin. Emit one TypeScript snippet for step 1. \
                 Use tools.call(name, params) for Company OS / workspace tools. \
                 Store outputs in variables; do not narrate tool JSON in prose."
            )
        } else {
            format!(
                "REPL output from step {step}:\n```\n{transcript}\n```\n\n\
                 Continue in TypeScript, or if the task is done print: console.log('DONE:', summary)."
            )
        };

        let llm_out = match client
            .complete(format!("SYSTEM:\n{system}\n\nUSER:\n{user_prompt}"))
            .await
        {
            Ok(t) => t,
            Err(e) => {
                run_status = "error".to_string();
                log_append.push_str(&format!("rlm_repl LLM error step={step}: {e}\n"));
                break;
            }
        };

        let code = extract_typescript_block(&llm_out);
        if code.trim().is_empty() {
            log_append.push_str(&format!("rlm_repl step={step}: empty code block\n"));
            final_reply = Some(llm_out);
            break;
        }

        if code.contains("DONE:") || code.contains("'DONE'") || code.contains("\"DONE\"") {
            log_append.push_str(&format!("rlm_repl step={step}: terminal DONE marker\n"));
            final_reply = Some(llm_out);
            break;
        }

        match run_executor_snippet(&code, &execution_id, workspace_root.as_deref()).await {
            Ok(exec) => {
                tool_calls += count_tool_calls_in_output(exec.output.as_deref());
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
        final_reply = Some(format!(
            "RLM REPL finished after {max_steps} steps. Last REPL output:\n{transcript}"
        ));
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
     Rules:\n\
     - Respond with a single TypeScript code block (```typescript ... ```) per turn.\n\
     - Use global `tools.search`, `tools.describe`, `tools.call` — results return to the REPL; \
       assign them to variables (e.g. const tasks = await tools.call('company_list_tasks', {})).\n\
     - Do NOT simulate tool output in comments; always call tools for real evidence.\n\
     - Prefer company_* tools for ledger/memory; use bash/read/grep for the workspace.\n\
     - When finished, `console.log('DONE:', '<summary>');` and stop.\n\
     - No markdown prose outside the code block."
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

async fn run_executor_snippet(
    code: &str,
    execution_id: &str,
    cwd: Option<&str>,
) -> anyhow::Result<ExecutorRunResult> {
    let base = executor_base_url();
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(120))
        .build()?;
    let mut body = json!({
        "code": code,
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

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    format!("{}…", s.chars().take(max).collect::<String>())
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
        .unwrap_or("(no reply)")
        .chars()
        .take(4000)
        .collect::<String>();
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
