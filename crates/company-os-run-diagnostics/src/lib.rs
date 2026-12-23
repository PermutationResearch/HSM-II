use serde_json::{json, Value};

pub fn classify_failure(
    status: &str,
    summary: Option<&str>,
    meta: Option<&Value>,
) -> Option<(String, f32, Value)> {
    let st = status.trim().to_ascii_lowercase();
    if !matches!(st.as_str(), "error" | "cancelled" | "failed") {
        return None;
    }

    // Only the host's failure object is diagnostic. Other metadata includes
    // schemas, prior attempts, policy versions and unrelated routing hints.
    let failure = meta.and_then(|m| m.get("failure"));
    let code = failure.and_then(|f| f.get("code")).and_then(Value::as_str);
    let detail = failure
        .and_then(|f| f.get("detail"))
        .and_then(Value::as_str);
    let text = format!(
        "{}\n{}",
        summary.unwrap_or_default(),
        detail.unwrap_or_default()
    )
    .to_ascii_lowercase();
    let diagnosis = code.and_then(known_code).or_else(|| receipt_failure(&text));
    if let Some((class, reason)) = diagnosis {
        return Some((
            class.into(),
            0.95,
            json!({
                "status":st, "reason_code":reason, "classifier":"terminal-v2",
                "summary_excerpt":summary.unwrap_or_default().chars().take(240).collect::<String>(),
            }),
        ));
    }

    // Evidence-based keyword-density scoring.
    // Each class starts at 0.50. Strong signals (unambiguous) add 0.25;
    // weak signals (corroborating) add 0.10. Score is capped at 0.95.
    // The class with the highest score wins; falls back to instruction_gap at 0.52
    // when no class accumulates any signal (score stays exactly at 0.50).
    let kd = |strong: &[&str], weak: &[&str]| -> f32 {
        let mut s = 0.50f32;
        for kw in strong {
            if text.contains(kw) {
                s += 0.25;
            }
        }
        for kw in weak {
            if text.contains(kw) {
                s += 0.10;
            }
        }
        s.min(0.95)
    };

    let s_schema = kd(
        &["invalid arguments", "required key", "schema validation"],
        &["schema", "json", "malformed", "unexpected field"],
    );
    let s_policy = kd(
        &["tool denied", "access denied", "not allowed"],
        &["permission", "unauthorized", "forbidden", "policy"],
    );
    let s_format = kd(
        &["parse error", "invalid format", "xml parse"],
        &["format", "xml", "parse", "syntax error"],
    );
    let s_context = kd(
        &["not found in context", "missing required context"],
        &["context", "missing", "not found", "undefined"],
    );
    let s_runtime = kd(
        &["connection refused", "connection timed out"],
        &[
            "timeout",
            "connection",
            "network",
            "unreachable",
            "unavailable",
        ],
    );
    let s_reasoning = kd(
        &["arithmetic error", "logic error"],
        &[
            "arithmetic",
            "wrong answer",
            "reasoning error",
            "incorrect reasoning",
        ],
    );

    let candidates = [
        ("schema_mismatch", s_schema),
        ("policy_or_permission", s_policy),
        ("format_error", s_format),
        ("context_missing", s_context),
        ("tool_runtime", s_runtime),
        ("reasoning_error", s_reasoning),
    ];

    let best = candidates
        .iter()
        .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
        .copied()
        .filter(|&(_, c)| c > 0.55);
    // No class is a better result than teaching the system a spurious cause.
    if best.is_none() && code == Some("host_reason_unreported") {
        return None;
    }
    let (class, conf) = best.unwrap_or(("instruction_gap", 0.52));

    Some((
        class.to_string(),
        conf,
        json!({
            "status": st, "classifier":"terminal-v2",
            "summary_excerpt": summary.unwrap_or("").chars().take(240).collect::<String>(),
        }),
    ))
}

/// Classify a run that a person marked as blocked.
///
/// The blocker is itself the verdict, so unlike [`classify_failure`] a host that
/// gave no reason cannot make it disappear.
pub fn classify_blocker(
    summary: Option<&str>,
    meta: Option<&Value>,
) -> Option<(String, f32, Value)> {
    classify_failure("error", summary, meta).or_else(|| classify_failure("error", summary, None))
}

type Diagnosis = (&'static str, &'static str);

fn known_code(code: &str) -> Option<Diagnosis> {
    Some(match code {
        "provider_key_missing" => ("tool_runtime", "provider_key_missing"),
        "context_length_exceeded" | "context_window_exceeded" => {
            ("context_missing", "context_length_exceeded")
        }
        "tool_result_unverified" => ("tool_runtime", "tool_result_unverified"),
        "tool_audit_missing" => ("tool_runtime", "tool_audit_missing"),
        "dispatch_refused" | "tool_denied" => ("policy_or_permission", "dispatch_refused"),
        "tool_error" => ("tool_runtime", "tool_error"),
        "provider_timeout" | "worker_timeout" => ("tool_runtime", "provider_timeout"),
        _ => return None,
    })
}

/// Map known desktop receipt failures without copying provider text to evidence.
pub fn receipt_failure(message: &str) -> Option<Diagnosis> {
    let text = message.to_ascii_lowercase();
    let code = if text.contains("no api key found for") {
        "provider_key_missing"
    } else if text.contains("exceeds the available context size") {
        "context_length_exceeded"
    } else if text.contains("company os tool ") && text.contains("has no successful result") {
        "tool_result_unverified"
    } else if text.contains("company os tool ") && text.contains("has no matching mcp audit") {
        "tool_audit_missing"
    } else {
        return None;
    };
    known_code(code)
}
