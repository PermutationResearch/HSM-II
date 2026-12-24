//! One tool-free OpenCode session per completion. Only the official CLI talks
//! to OpenCode. Its exported assistant message supplies model and usage evidence.
use super::client::{LlmProvider, LlmRequest, LlmResponse, PromptTokensDetails, Usage};
use crate::model_config::OPENCODE_FREE_MODEL as MODEL;
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
};

#[derive(Debug, thiserror::Error)]
pub(crate) enum OpenCodeFreeLimit {
    #[error("OpenCode free quota exhausted. Retry after {0} seconds.")]
    RetryAfter(u64),
    #[error("OpenCode free quota exhausted")]
    Unspecified,
}

pub(super) fn binary(path: &str) -> Result<&Path> {
    let path = Path::new(path);
    ensure!(
        path.is_absolute() && path.is_file(),
        "set HSM_VENDOR_CLI_OPENCODE_BIN to the absolute path of the OpenCode executable"
    );
    Ok(path)
}

pub(super) async fn complete(
    path: &str,
    data_home: Option<&Path>,
    request: &LlmRequest,
    timeout: Duration,
) -> Result<LlmResponse> {
    ensure!(request.model == MODEL, "OpenCode requires {MODEL}");
    ensure!(!request.messages.is_empty(), "empty OpenCode conversation");
    let executable = binary(path)?;
    if let Some(dir) = data_home {
        ensure!(
            dir.is_absolute() && dir.is_dir(),
            "HSM_OPENCODE_DATA_HOME must be an existing absolute directory"
        );
    }
    let home = tempfile::Builder::new().prefix("hsm-opencode-").tempdir()?;
    let mut body = json!({ "temperature": request.temperature });
    if let Some(top_p) = request.top_p {
        body["top_p"] = json!(top_p);
    }
    if let Some(max_tokens) = request.max_tokens {
        body["max_tokens"] = json!(max_tokens);
    }
    // v2 reads this file in each private server, including session export.
    let config = json!({
        "model": MODEL, "update": "disable",
        "providers": { "opencode": { "body": body } },
        "agents": { "hsm": {
            "mode": "primary", "steps": 1, "model": MODEL,
            "description": "Answer the supplied HSM conversation in one turn.",
        }},
        "permissions": [{"action":"*", "resource":"*", "effect":"deny"}],
        "policies": [
            {"action":"provider.use", "resource":"*", "effect":"deny"},
            {"action":"provider.use", "resource":"opencode", "effect":"allow"},
            {"action":"tool.use", "resource":"*", "effect":"deny"},
        ]
    });
    let config_dir = home.path().join(".config/opencode");
    tokio::fs::create_dir_all(&config_dir).await?;
    tokio::fs::write(config_dir.join("opencode.json"), config.to_string()).await?;
    let command = || {
        let mut cmd = Command::new(executable);
        cmd.env_clear()
            .current_dir(home.path())
            .env("HOME", home.path())
            .env("TMPDIR", home.path())
            .env("PATH", "/usr/bin:/bin")
            .kill_on_drop(true);
        if let Some(dir) = data_home {
            cmd.env("XDG_DATA_HOME", dir);
        }
        cmd
    };
    // OpenCode accepts a single turn. Keep the transcript framed, including
    // the original roles and external-source annotations, and off argv.
    let prompt = format!(
        "Answer the final turn of this JSON conversation. Return only the answer.\n{}",
        serde_json::to_string(&request.messages)?
    );
    tokio::time::timeout(timeout, async {
        // The public catalog lists free models even when logged out. Require
        // the configured connection before handing any prompt to the CLI.
        if data_home.is_some() {
            let (status, accounts) =
                invoke(command().args(["auth", "list", "--standalone"]), None).await?;
            ensure!(
                status.success()
                    && accounts
                        .lines()
                        .any(|line| line.split_whitespace().next() == Some("OpenCode")),
                "OpenCode login required for the configured HSM profile"
            );
        }
        let (status, catalog) = invoke(command().args(["models", "--standalone"]), None).await?;
        ensure!(
            status.success() && catalog.lines().any(|id| id.trim() == MODEL),
            "OpenCode v2 must list {MODEL}"
        );
        let (status, run) = invoke(
            command().args([
                "run",
                "--standalone",
                "--agent",
                "hsm",
                "--format",
                "json",
                "--model",
                MODEL,
                "--title",
                "HSM inference",
            ]),
            Some(&prompt),
        )
        .await?;
        let mut session = None;
        for line in run.lines() {
            let event: Value = serde_json::from_str(line).context("invalid OpenCode event")?;
            match event["type"].as_str() {
                // v2 emits errors on stdout even when the process exits nonzero.
                Some("error") if event["error"]["type"] == "provider.free-limit" => {
                    let limit = match event["error"]["retryAfterMs"].as_u64() {
                        Some(ms) => OpenCodeFreeLimit::RetryAfter(ms.div_ceil(1000)),
                        None => OpenCodeFreeLimit::Unspecified,
                    };
                    return Err(limit.into());
                }
                Some("error") => bail!("OpenCode inference failed"),
                Some("tool_use" | "tool") => bail!("unexpected tool call in OpenCode inference"),
                Some("text") => session = event["sessionID"].as_str().map(str::to_owned),
                _ => {}
            }
        }
        ensure!(status.success(), "OpenCode v2 run failed with {status}");
        let id = session
            .filter(|id| id.starts_with("ses_"))
            .context("OpenCode returned no text session")?;
        let (status, export) = invoke(
            command().args(["session", "export", &id, "--standalone"]),
            None,
        )
        .await?;
        ensure!(status.success(), "OpenCode v2 session export failed");
        parse_export(&serde_json::from_str(&export)?, &id)
    })
    .await
    .context("OpenCode timed out while waiting for free inference")?
}

async fn invoke(
    cmd: &mut Command,
    input: Option<&str>,
) -> Result<(std::process::ExitStatus, String)> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("could not start OpenCode")?;
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child
        .stdout
        .take()
        .unwrap()
        .take(super::client::MAX_LLM_RESPONSE_BYTES as u64 + 1);
    let mut output = String::new();
    let (_, _, status) = tokio::try_join!(
        async move {
            if let Some(prompt) = input {
                stdin.write_all(prompt.as_bytes()).await?;
            }
            drop(stdin);
            Ok::<_, anyhow::Error>(())
        },
        async {
            stdout.read_to_string(&mut output).await?;
            ensure!(
                output.len() <= super::client::MAX_LLM_RESPONSE_BYTES,
                "OpenCode response too large"
            );
            Ok(())
        },
        async { Ok(child.wait().await?) }
    )?;
    Ok((status, output))
}

fn parse_export(export: &Value, session: &str) -> Result<LlmResponse> {
    let info = &export["info"];
    ensure!(
        info["id"] == session && info["outcome"] == "succeeded",
        "incomplete or mismatched OpenCode session"
    );
    // The last record in v2 is normally an idle marker. This agent gets
    // exactly one assistant turn, with no tools or unaccounted extra steps.
    let mut answers = export["messages"]
        .as_array()
        .context("missing OpenCode messages")?
        .iter()
        .filter(|m| m["type"] == "assistant");
    let message = answers
        .next()
        .context("missing OpenCode assistant message")?;
    ensure!(
        answers.next().is_none() && message["error"].is_null() && message["finish"] == "stop",
        "incomplete OpenCode response"
    );
    let model = format!(
        "{}/{}",
        message["model"]["providerID"].as_str().unwrap_or_default(),
        message["model"]["id"].as_str().unwrap_or_default()
    );
    ensure!(
        model == MODEL
            && info["model"]["id"] == message["model"]["id"]
            && info["model"]["providerID"] == "opencode"
            && info["cost"].as_f64() == Some(0.0)
            && message["cost"].as_f64() == Some(0.0),
        "unexpected OpenCode model or cost"
    );
    let content: String = message["content"]
        .as_array()
        .context("missing OpenCode parts")?
        .iter()
        .filter(|p| p["type"] == "text")
        .filter_map(|p| p["text"].as_str())
        .collect();
    ensure!(!content.trim().is_empty(), "empty OpenCode answer");
    let tokens = &message["tokens"];
    let count = |value: &Value| {
        value
            .as_u64()
            .context("missing OpenCode usage")
            .map(|n| n as usize)
    };
    let prompt_tokens_details = PromptTokensDetails {
        cached_tokens: count(&tokens["cache"]["read"])?,
        cache_write_tokens: count(&tokens["cache"]["write"])?,
    };
    let prompt_tokens = count(&tokens["input"])?
        + prompt_tokens_details.cached_tokens
        + prompt_tokens_details.cache_write_tokens;
    let completion_tokens = count(&tokens["output"])? + count(&tokens["reasoning"])?;
    Ok(LlmResponse {
        model,
        provider: LlmProvider::OpenCode,
        content,
        latency_ms: 0,
        usage: Usage {
            prompt_tokens,
            completion_tokens,
            total_tokens: prompt_tokens + completion_tokens,
            prompt_tokens_details,
        },
    })
}
