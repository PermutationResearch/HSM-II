use serde_json::{json, Value};

pub fn classify_failure(
    status: &str,
    summary: Option<&str>,
    meta: Option<&Value>,
) -> Option<(String, f32, Value)> {
    let st = status.trim().to_ascii_lowercase();
    let mut bag = String::new();
    if let Some(s) = summary {
        bag.push_str(s);
        bag.push('\n');
    }
    if let Some(m) = meta {
        bag.push_str(&m.to_string());
    }
    let text = bag.to_ascii_lowercase();
    if st != "error"
        && st != "cancelled"
        && !text.contains("error")
        && !text.contains("failed")
        && !text.contains("timeout")
    {
        return None;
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
        &["math", "arithmetic", "reason", "incorrect", "wrong answer"],
    );

    let candidates = [
        ("schema_mismatch", s_schema),
        ("policy_or_permission", s_policy),
        ("format_error", s_format),
        ("context_missing", s_context),
        ("tool_runtime", s_runtime),
        ("reasoning_error", s_reasoning),
    ];

    let (class, conf) = candidates
        .iter()
        .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
        .copied()
        .filter(|&(_, c)| c > 0.55)
        .unwrap_or(("instruction_gap", 0.52));

    Some((
        class.to_string(),
        conf,
        json!({
            "status": st,
            "summary_excerpt": summary.unwrap_or("").chars().take(240).collect::<String>(),
        }),
    ))
}
