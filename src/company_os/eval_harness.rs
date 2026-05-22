//! Deterministic check-function evaluation against stored agent-run traces.
//!
//! Stage-2 of the two-stage self-improvement eval pipeline.
//! Stage-1 (statistical) runs inside `post_replay_proposal`; stage-2 runs here
//! and is invoked after a pack is curated.

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

// ---------------------------------------------------------------------------
// Public types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct CheckFunction {
    pub id: Uuid,
    pub invariant_name: String,
    pub description: String,
    /// `must_contain` | `must_not_contain` | `regex` | `json_path_exists`
    pub check_kind: String,
    /// The pattern / path / keyword to evaluate
    pub check_body: String,
    /// `output` | `tool_input` | `any_step`
    pub applies_to: String,
    /// `warn` | `fail`
    pub severity: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckResult {
    pub invariant_name: String,
    pub passed: bool,
    pub severity: String,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalResult {
    pub pack_id: Uuid,
    pub stage: String,
    pub passed: bool,
    pub total_checks: usize,
    pub failed_checks: usize,
    pub warn_checks: usize,
    pub check_results: Vec<CheckResult>,
}

// ---------------------------------------------------------------------------
// Core evaluation logic
// ---------------------------------------------------------------------------

/// Run all applicable check functions against a single trace's steps.
pub fn evaluate_trace_steps(steps: &[Value], checks: &[CheckFunction]) -> Vec<CheckResult> {
    let mut results = Vec::new();

    for check in checks {
        let targets: Vec<String> = steps
            .iter()
            .filter_map(|s| extract_target(s, &check.applies_to))
            .collect();

        let (passed, detail) = evaluate_check(check, &targets);
        results.push(CheckResult {
            invariant_name: check.invariant_name.clone(),
            passed,
            severity: check.severity.clone(),
            detail,
        });
    }

    results
}

fn extract_target(step: &Value, applies_to: &str) -> Option<String> {
    match applies_to {
        "output" => {
            let kind = step.get("step_kind")?.as_str()?;
            if kind == "tool_end" || kind == "llm_call" {
                step.get("output").and_then(|v| {
                    v.as_str()
                        .map(|s| s.to_string())
                        .or_else(|| Some(v.to_string()))
                })
            } else {
                None
            }
        }
        "tool_input" => {
            let kind = step.get("step_kind")?.as_str()?;
            if kind == "tool_start" {
                step.get("input").and_then(|v| {
                    v.as_str()
                        .map(|s| s.to_string())
                        .or_else(|| Some(v.to_string()))
                })
            } else {
                None
            }
        }
        "any_step" => {
            let mut parts = vec![];
            if let Some(i) = step.get("input") {
                parts.push(i.to_string());
            }
            if let Some(o) = step.get("output") {
                parts.push(o.to_string());
            }
            if parts.is_empty() {
                None
            } else {
                Some(parts.join(" "))
            }
        }
        _ => None,
    }
}

fn evaluate_check(check: &CheckFunction, targets: &[String]) -> (bool, Option<String>) {
    if targets.is_empty() {
        return (true, Some("no applicable steps found".to_string()));
    }

    let combined = targets.join("\n");

    match check.check_kind.as_str() {
        "must_contain" => {
            let found = combined.contains(&check.check_body);
            let detail = if found {
                None
            } else {
                Some(format!("required string not found: {:?}", check.check_body))
            };
            (found, detail)
        }
        "must_not_contain" => {
            let found = combined.contains(&check.check_body);
            let detail = if found {
                Some(format!("forbidden string found: {:?}", check.check_body))
            } else {
                None
            };
            (!found, detail)
        }
        "regex" => match Regex::new(&check.check_body) {
            Ok(re) => {
                let found = re.is_match(&combined);
                let detail = if found {
                    None
                } else {
                    Some(format!("regex did not match: {}", check.check_body))
                };
                (found, detail)
            }
            Err(e) => (false, Some(format!("invalid regex: {e}"))),
        },
        "json_path_exists" => {
            // Simple dotted-path existence check (no array indexing).
            let found = targets.iter().any(|t| {
                if let Ok(val) = serde_json::from_str::<Value>(t) {
                    json_path_exists(&val, &check.check_body)
                } else {
                    false
                }
            });
            let detail = if found {
                None
            } else {
                Some(format!("json path not found: {}", check.check_body))
            };
            (found, detail)
        }
        other => (false, Some(format!("unknown check_kind: {other}"))),
    }
}

fn json_path_exists(val: &Value, path: &str) -> bool {
    let mut cur = val;
    for key in path.split('.') {
        match cur.get(key) {
            Some(next) => cur = next,
            None => return false,
        }
    }
    true
}

// ---------------------------------------------------------------------------
// Full pack evaluation (loads traces + check functions from DB)
// ---------------------------------------------------------------------------

/// Run all check functions from `failure_class` against all target traces in `pack_id`.
/// Returns an aggregate `EvalResult`.
pub async fn run_eval(
    pool: &PgPool,
    company_id: Uuid,
    pack_id: Uuid,
    failure_class: &str,
) -> Result<EvalResult, sqlx::Error> {
    // 1. Load check functions for this class (+ global ones where failure_class IS NULL).
    let checks: Vec<CheckFunction> = sqlx::query_as::<_, CheckFunction>(
        r#"SELECT id, invariant_name, description, check_kind, check_body, applies_to, severity
           FROM si_check_functions
           WHERE company_id = $1
             AND (failure_class = $2 OR failure_class IS NULL)"#,
    )
    .bind(company_id)
    .bind(failure_class)
    .fetch_all(pool)
    .await?;

    if checks.is_empty() {
        return Ok(EvalResult {
            pack_id,
            stage: "trace_replay".into(),
            passed: true,
            total_checks: 0,
            failed_checks: 0,
            warn_checks: 0,
            check_results: vec![],
        });
    }

    // 2. Load target trace IDs from the benchmark pack.
    let trace_ids: Vec<Uuid> = sqlx::query_scalar::<_, Uuid>(
        r#"SELECT bt.trace_id
           FROM si_benchmark_traces bt
           WHERE bt.pack_id = $1 AND bt.role = 'target'"#,
    )
    .bind(pack_id)
    .fetch_all(pool)
    .await?;

    // 3. For each trace, load its steps and run checks.
    let mut all_results: Vec<CheckResult> = Vec::new();

    for trace_id in &trace_ids {
        let steps = crate::company_os::trace_store::load_trace_steps(pool, *trace_id).await;
        let mut results = evaluate_trace_steps(&steps, &checks);
        all_results.append(&mut results);
    }

    // 4. Aggregate.
    let failed_checks = all_results
        .iter()
        .filter(|r| !r.passed && r.severity == "fail")
        .count();
    let warn_checks = all_results
        .iter()
        .filter(|r| !r.passed && r.severity == "warn")
        .count();
    let total_checks = all_results.len();
    let passed = failed_checks == 0;

    Ok(EvalResult {
        pack_id,
        stage: "trace_replay".into(),
        passed,
        total_checks,
        failed_checks,
        warn_checks,
        check_results: all_results,
    })
}
