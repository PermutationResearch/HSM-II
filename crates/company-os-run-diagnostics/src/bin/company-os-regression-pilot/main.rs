//! Synthetic terminal receipts. Both arms run against exactly the same inputs.
//! The frozen arm is the original classifier at 32b7afe98f04.
mod baseline;

use serde_json::{json, Value};

fn evaluate(case: usize, variant: &str, repeat: usize) -> Value {
    let (scenario, status, code, detail, expected) = match case {
        1 => (
            "health_success",
            "success",
            "",
            "health check completed",
            None,
        ),
        2 => (
            "tool_error",
            "error",
            "tool_error",
            "tool failed",
            Some("tool_runtime"),
        ),
        3 => (
            "result_missing",
            "error",
            "host_reason_unreported",
            "Company OS tool company_os_health has no successful result",
            Some("tool_runtime"),
        ),
        4 => (
            "result_id_mismatch",
            "error",
            "tool_result_unverified",
            "unmatched result id",
            Some("tool_runtime"),
        ),
        5 => (
            "audit_missing",
            "error",
            "host_reason_unreported",
            "Company OS tool company_os_health has no matching MCP audit",
            Some("tool_runtime"),
        ),
        6 => (
            "provider_unconfigured",
            "error",
            "host_reason_unreported",
            "No API key found for anthropic",
            Some("tool_runtime"),
        ),
        7 => (
            "context_overflow",
            "error",
            "host_reason_unreported",
            "request (12195 tokens) exceeds the available context size (4096 tokens)",
            Some("context_missing"),
        ),
        8 => (
            "dispatch_refusal",
            "error",
            "dispatch_refused",
            "tool denied",
            Some("policy_or_permission"),
        ),
        9 => (
            "timeout_reconciled",
            "success",
            "",
            "prior timeout reconciled",
            None,
        ),
        10 => ("task_created", "success", "", "task created", None),
        _ => unreachable!(),
    };
    // Exercise the same situation with five different distractors seen on real runs.
    let mut meta = match repeat {
        1 => json!({}),
        2 => json!({"policy_version":"v1"}),
        3 => json!({"schema":"hsm.run.v1"}),
        4 => json!({"prior_attempt":{"error":"timeout"}}),
        5 => json!({"reason":"retry","previous":"invalid arguments"}),
        _ => unreachable!(),
    };
    if !code.is_empty() {
        meta["failure"] = json!({"code":code,"message":detail});
    }
    let classifier = match variant {
        "baseline" => baseline::classify_failure,
        "candidate" => company_os_run_diagnostics::classify_failure,
        _ => unreachable!(),
    };
    let result = classifier(status, Some(detail), Some(&meta));
    let observed = result.as_ref().map(|v| v.0.as_str());
    json!({"scenario":scenario,"passed":observed == expected, "expected":expected,"observed":observed,
           "reason_code":result.as_ref().and_then(|v|v.2.get("reason_code"))})
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if let [flag1, case, flag2, variant, flag3, repeat] = &args[..] {
        if flag1 == "--case"
            && flag2 == "--variant"
            && flag3 == "--repeat"
            && matches!(variant.as_str(), "baseline" | "candidate")
        {
            if let (Ok(case @ 1..=10), Ok(repeat @ 1..=5)) = (case.parse(), repeat.parse()) {
                println!("{}", evaluate(case, variant, repeat));
                return;
            }
        }
    }
    eprintln!("usage: company-os-regression-pilot --case 1..10 --variant baseline|candidate --repeat 1..5");
    std::process::exit(2);
}
