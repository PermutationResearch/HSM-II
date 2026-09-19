//! Turn-level rubrics: deterministic checks, optional semantic judge, grounding, tool JSON shape.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use crate::llm::client::{LlmClient, LlmRequest, Message};
use crate::llm::{JudgeClient, JudgeRequest};

use super::tasks::Turn;

/// Threshold for keyword-only deterministic pass (`HSM_EVAL_KEYWORD_PASS` overrides).
pub fn deterministic_keyword_threshold() -> f64 {
    std::env::var("HSM_EVAL_KEYWORD_PASS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0.45)
}

pub fn grounding_pass_threshold() -> f64 {
    std::env::var("HSM_EVAL_GROUNDING_PASS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0.12)
}

/// Enable an extra semantic-judge call per turn for pass/fail (`HSM_EVAL_LLM_JUDGE=1`).
pub fn llm_judge_enabled() -> bool {
    matches_env_truthy("HSM_EVAL_LLM_JUDGE")
}

fn openjev_eval_judge_configured() -> bool {
    match std::env::var("HSM_JUDGE_PROVIDER_ORDER") {
        Ok(order) => order
            .split(',')
            .map(str::trim)
            .any(|provider| matches!(provider.to_ascii_lowercase().as_str(), "openjev" | "jev")),
        Err(_) => std::env::var("OPENJEV_BASE_URL").is_ok_and(|url| !url.trim().is_empty()),
    }
}

fn matches_env_truthy(key: &str) -> bool {
    std::env::var(key)
        .map(|v| {
            let s = v.trim().to_ascii_lowercase();
            s == "1" || s == "true" || s == "yes"
        })
        .unwrap_or(false)
}

#[derive(Clone, Debug, Default)]
pub struct RubricExtras {
    pub deterministic_pass: bool,
    pub grounding_applicable: bool,
    pub grounding_score: f64,
    pub grounding_pass: bool,
    pub tool_check_applicable: bool,
    pub tool_pass: Option<bool>,
    pub llm_judge_pass: Option<bool>,
    pub llm_judge_notes: Option<String>,
    /// Penalize overlong/off-topic responses even when keyword match is high.
    pub concision_relevance_score: f64,
    pub judge_prompt_tokens: usize,
    pub judge_completion_tokens: usize,
    pub judge_llm_calls: u32,
}

pub fn evaluate_turn_rubric(
    turn: &Turn,
    response: &str,
    injected_memory_context: &str,
    keyword_score: f64,
) -> RubricExtras {
    let kw_thr = deterministic_keyword_threshold();
    let deterministic_pass = keyword_score >= kw_thr;
    let concision_relevance_score = concision_relevance_score(&turn.user, response, keyword_score);

    let (grounding_applicable, grounding_score, grounding_pass) =
        grounding_metrics(turn.requires_recall, injected_memory_context, response);

    let (tool_check_applicable, tool_pass) = tool_metrics(turn, response);

    RubricExtras {
        deterministic_pass,
        grounding_applicable,
        grounding_score,
        grounding_pass,
        tool_check_applicable,
        tool_pass,
        concision_relevance_score,
        ..Default::default()
    }
}

fn concision_relevance_score(user_prompt: &str, response: &str, keyword_score: f64) -> f64 {
    let resp_len = response.chars().count();
    let user_len = user_prompt.chars().count().max(1);
    let ratio = resp_len as f64 / user_len as f64;

    // Strong penalties only when responses are both long and weakly aligned.
    if resp_len > 2600 && ratio > 16.0 && keyword_score < 0.45 {
        return 0.15;
    }
    if resp_len > 1800 && ratio > 12.0 && keyword_score < 0.60 {
        return 0.35;
    }
    if resp_len > 1200 && ratio > 8.0 && keyword_score < 0.70 {
        return 0.60;
    }
    1.0
}

pub fn rubric_turn_pass(extras: &RubricExtras) -> bool {
    let tool_ok = extras.tool_pass.unwrap_or(true);
    extras.deterministic_pass && extras.grounding_pass && tool_ok
}

pub fn rubric_turn_pass_with_llm(extras: &RubricExtras) -> bool {
    if let Some(false) = extras.llm_judge_pass {
        return false;
    }
    rubric_turn_pass(extras)
}

/// Overlap of content words from injected context found in response (recall / grounding).
/// Strip structured list markers so grounding measures overlap with **memory payload**, not `[belief score=…]` scaffolding (which models rarely echo verbatim).
pub fn injected_text_for_grounding_overlap(injected_memory_context: &str) -> String {
    let mut parts = Vec::new();
    for line in injected_memory_context.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let body = if let Some(idx) = line.find("] ") {
            line[idx + 2..].trim()
        } else if let Some(idx) = line.rfind(']') {
            // e.g. `]foo` without space — take after `]`
            line[idx + 1..].trim()
        } else {
            line
        };
        if !body.is_empty() {
            parts.push(body);
        }
    }
    parts.join("\n")
}

pub fn grounding_metrics(
    requires_recall: bool,
    injected_memory_context: &str,
    response: &str,
) -> (bool, f64, bool) {
    if !requires_recall || injected_memory_context.trim().is_empty() {
        return (false, 1.0, true);
    }
    let for_overlap = injected_text_for_grounding_overlap(injected_memory_context);
    let mut ctx_words = tokenize_for_overlap(&for_overlap);
    if ctx_words.is_empty() {
        ctx_words = tokenize_for_overlap(injected_memory_context);
    }
    if ctx_words.is_empty() {
        return (true, 1.0, true);
    }
    let resp_lower = response.to_lowercase();
    let hits = ctx_words.iter().filter(|w| resp_lower.contains(*w)).count();
    let score = hits as f64 / ctx_words.len() as f64;
    let pass = score >= grounding_pass_threshold();
    (true, score, pass)
}

fn tokenize_for_overlap(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() > 3)
        .map(std::string::ToString::to_string)
        .collect::<std::collections::HashSet<_>>()
        .into_iter()
        .collect()
}

/// Best-effort extraction of `{"tool":...,"parameters":{...}}` from model text.
pub fn parse_tool_json(text: &str) -> Option<(String, Value)> {
    let trimmed = text.trim();
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        return tool_from_value(v);
    }
    // Markdown fence
    if let Some(start) = trimmed.find("```") {
        let after = &trimmed[start + 3..];
        let after = after.strip_prefix("json").unwrap_or(after).trim();
        if let Some(end) = after.find("```") {
            let inner = after[..end].trim();
            if let Ok(v) = serde_json::from_str::<Value>(inner) {
                return tool_from_value(v);
            }
        }
    }
    // Last {...} block
    if let Some(open) = trimmed.rfind('{') {
        if let Some(close) = trimmed.rfind('}') {
            if close > open {
                let slice = &trimmed[open..=close];
                if let Ok(v) = serde_json::from_str::<Value>(slice) {
                    return tool_from_value(v);
                }
            }
        }
    }
    None
}

fn tool_from_value(v: Value) -> Option<(String, Value)> {
    let obj = v.as_object()?;
    let name = obj.get("tool")?.as_str()?.to_string();
    let params = obj
        .get("parameters")
        .cloned()
        .unwrap_or(Value::Object(Default::default()));
    Some((name, params))
}

pub fn tool_metrics(turn: &Turn, response: &str) -> (bool, Option<bool>) {
    let Some(ref expected) = turn.expected_tool else {
        return (false, None);
    };
    let Some((name, params)) = parse_tool_json(response) else {
        return (true, Some(false));
    };
    if name != *expected {
        return (true, Some(false));
    }
    let obj = params.as_object();
    let Some(obj) = obj else {
        return (true, Some(false));
    };
    for key in &turn.expected_arg_keys {
        if !obj.contains_key(key) {
            return (true, Some(false));
        }
    }
    (true, Some(true))
}

pub async fn llm_judge_turn(
    client: &LlmClient,
    model: &str,
    turn: &Turn,
    response: &str,
) -> anyhow::Result<(Option<bool>, Option<String>, usize, usize, u32)> {
    if !llm_judge_enabled() {
        return Ok((None, None, 0, 0, 0u32));
    }
    let kws = turn.expected_keywords.join(", ");
    if openjev_eval_judge_configured() {
        let judge = JudgeClient::from_env()?;
        let judged = judge
            .judge(JudgeRequest {
                state: json!({
                    "user_request": turn.user,
                    "assistant_answer": response,
                    "reference_keywords": turn.expected_keywords,
                }),
                instructions: "Does the assistant answer satisfy the user request? Choose pass or fail. Be lenient about wording; reference keywords are not exhaustive.".into(),
                choices: BTreeMap::from([
                    (
                        "fail".into(),
                        json!("The answer is off-topic, unhelpful, or does not cover the requested task."),
                    ),
                    (
                        "pass".into(),
                        json!("The answer is on-topic, helpful, and covers the requested task."),
                    ),
                ]),
            })
            .await?;
        let pass = match judged.choice.as_str() {
            "pass" => true,
            "fail" => false,
            choice => {
                return Err(anyhow::anyhow!(
                    "judge returned unexpected choice {choice:?}"
                ))
            }
        };
        let note = format!(
            "provider={} model={} selected={} score={:.6} probabilities={}",
            judged.provider.label(),
            judged.model,
            judged.choice,
            judged.confidence,
            serde_json::to_string(&judged.probabilities)?,
        );
        return Ok((
            Some(pass),
            Some(note),
            judged.input_tokens.unwrap_or(0),
            judged.output_tokens.unwrap_or(0),
            1u32,
        ));
    }
    let sys = "You grade an assistant turn. Reply with ONLY compact JSON: {\"pass\":true|false,\"reason\":\"one short sentence\"}. Pass if the answer is on-topic, helpful, and covers the task; be lenient on wording.";
    let user = format!(
        "User request:\n{}\n\nAssistant answer:\n{}\n\nReference keywords (not exhaustive): {}",
        turn.user, response, kws
    );
    let req = LlmRequest {
        model: model.to_string(),
        messages: vec![Message::system(sys), Message::user(&user)],
        temperature: 0.0,
        max_tokens: Some(200),
        ..LlmRequest::default()
    };
    let resp = client.chat(req).await?;
    let parsed = parse_judge_json(&resp.content);
    Ok((
        parsed.as_ref().map(|(p, _)| *p),
        parsed.map(|(_, r)| r),
        resp.usage.prompt_tokens,
        resp.usage.completion_tokens,
        1u32,
    ))
}

fn parse_judge_json(text: &str) -> Option<(bool, String)> {
    let v: Value = serde_json::from_str(text.trim()).ok()?;
    let pass = v.get("pass")?.as_bool()?;
    let reason = v
        .get("reason")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    Some((pass, reason))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grounding_strip_keeps_payload_words() {
        let injected = "- [belief score=0.40 task=se-01] openapi webhook pagination\n- [session=2 score=0.10] discussed rate limits";
        let s = injected_text_for_grounding_overlap(injected);
        assert!(s.contains("openapi"));
        assert!(s.contains("pagination"));
        assert!(!s.contains("[belief"));
        let (_, score, _) = grounding_metrics(
            true,
            injected,
            "We use OpenAPI with webhooks and pagination.",
        );
        assert!(score > 0.2);
    }
}
