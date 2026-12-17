//! Paired offline measurement of the task-aware pilot at the verified projection boundary.
//!
//! These labeled observations measure retained evidence, serialized visible bytes and
//! local reduction latency. They do not measure task success, action preservation,
//! model tokenizer counts, prompt caching or provider billing.

use std::{sync::Arc, time::Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::spill::{
    recall_tool_result, spill_tool_result, DeterministicEvidenceReducer, EvidenceReducer,
    EvidenceReductionContext, MemorySpillStore, ObservationProjectionPolicy,
    PendingObservationProjection,
};
use crate::TaskAwareEvidenceReducer;

/// Caller-supplied labels are trimmed source lines expected to remain model-visible.
/// Input sources are intentionally excluded from the resulting report.
#[derive(Clone, Debug, Deserialize)]
pub struct CompressionEvalFixture {
    pub id: String,
    pub source: String,
    pub task_goal: String,
    pub tool_name: String,
    pub tool_arguments: Value,
    pub succeeded: bool,
    pub required_quotes: Vec<String>,
    #[serde(default)]
    pub irrelevant_quotes: Vec<String>,
}

/// Both reducers use exactly the same preview and quotation limits.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct CompressionEvalBudget {
    pub preview_bytes: usize,
    pub max_quote_lines: usize,
}

impl Default for CompressionEvalBudget {
    fn default() -> Self {
        Self {
            preview_bytes: 1536,
            max_quote_lines: 8,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct CompressionReducerMeasurement {
    pub visible_bytes: usize,
    pub estimated_tokens: usize,
    pub verified_receipt: bool,
    pub selected_reducer: Option<String>,
    pub fallback: bool,
    pub retained_required_quotes: usize,
    pub required_quotes: usize,
    pub retained_irrelevant_quotes: usize,
    pub irrelevant_quotes: usize,
    pub reduction_and_verification_microseconds: u128,
}

#[derive(Clone, Debug, Serialize)]
pub struct CompressionFixtureMeasurement {
    pub id: String,
    pub source_bytes: usize,
    pub source_digest: String,
    pub original_recalled_and_digest_verified: bool,
    pub baseline: CompressionReducerMeasurement,
    pub task_aware: CompressionReducerMeasurement,
}

#[derive(Clone, Debug, Serialize)]
pub struct CompressionEvalTotals {
    pub visible_bytes: usize,
    pub estimated_tokens: usize,
    pub retained_required_quotes: usize,
    pub required_quotes: usize,
    pub fallback_count: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct CompressionEvalReport {
    pub schema: &'static str,
    pub measurement_scope: &'static str,
    pub token_estimate_method: &'static str,
    pub budget: CompressionEvalBudget,
    pub fixtures: Vec<CompressionFixtureMeasurement>,
    pub baseline: CompressionEvalTotals,
    pub task_aware: CompressionEvalTotals,
}

/// Runs the current deterministic reducer and task-aware reducer on the same
/// persisted observation, including receipt validation and size fallback.
pub async fn evaluate_task_aware_compression(
    fixtures: &[CompressionEvalFixture],
    budget: CompressionEvalBudget,
) -> Result<CompressionEvalReport, String> {
    let store = Arc::new(MemorySpillStore::default());
    let mut measurements = Vec::with_capacity(fixtures.len());
    for (index, fixture) in fixtures.iter().enumerate() {
        if fixture
            .required_quotes
            .iter()
            .chain(&fixture.irrelevant_quotes)
            .any(|quote| {
                quote.trim().is_empty() || !fixture.source.lines().any(|line| line.trim() == quote)
            })
        {
            return Err(format!(
                "fixture {} has a label absent from its source",
                fixture.id
            ));
        }
        // A distinct turn guarantees that duplicate fixture IDs do not replace an original.
        let spilled = spill_tool_result(
            store.clone(),
            "compression-eval",
            index as u64,
            &fixture.id,
            &fixture.source,
            budget.preview_bytes,
        )
        .await
        .map_err(|error| error.to_string())?;
        let context = EvidenceReductionContext {
            task_goal: fixture.task_goal.clone(),
            tool_name: fixture.tool_name.clone(),
            tool_arguments: fixture.tool_arguments.clone(),
        };
        let baseline = measure(
            fixture,
            budget,
            &spilled,
            &DeterministicEvidenceReducer,
            &context,
            false,
        )
        .await;
        let task_aware = measure(
            fixture,
            budget,
            &spilled,
            &TaskAwareEvidenceReducer,
            &context,
            true,
        )
        .await;
        let recalled = if spilled.locator.is_empty() {
            // Small results were never spilled; report that recall was not exercised.
            false
        } else {
            recall_tool_result(
                store.clone(),
                "compression-eval",
                &spilled.locator,
                &spilled.content_digest,
            )
            .await
            .map_err(|error| error.to_string())?
                == fixture.source
        };
        measurements.push(CompressionFixtureMeasurement {
            id: fixture.id.clone(),
            source_bytes: fixture.source.len(),
            source_digest: spilled.content_digest,
            original_recalled_and_digest_verified: recalled,
            baseline,
            task_aware,
        });
    }
    let baseline = totals(measurements.iter().map(|row| &row.baseline));
    let task_aware = totals(measurements.iter().map(|row| &row.task_aware));
    Ok(CompressionEvalReport {
        schema: "hsm.task_aware_compression_eval.v1",
        measurement_scope: "offline labeled evidence retention and local projection cost; no model task-success or action-preservation evaluation",
        token_estimate_method: "sum of ceil(serialized model-visible UTF-8 bytes / 4) per observation; estimate only, not tokenizer counts or provider billing",
        budget,
        fixtures: measurements,
        baseline,
        task_aware,
    })
}

async fn measure(
    fixture: &CompressionEvalFixture,
    budget: CompressionEvalBudget,
    spilled: &crate::SpilledToolResult,
    reducer: &dyn EvidenceReducer,
    context: &EvidenceReductionContext,
    task_aware: bool,
) -> CompressionReducerMeasurement {
    let started = Instant::now();
    let projection = PendingObservationProjection::from_spilled_with_task_reducer(
        ObservationProjectionPolicy::VerifiedEvidenceReceipt {
            max_quote_lines: budget.max_quote_lines,
        },
        fixture.source.clone(),
        spilled,
        fixture.succeeded,
        Some(reducer),
        context,
    )
    .await;
    let elapsed = started.elapsed().as_micros();
    let visible = projection.compact_text();
    let receipt = serde_json::from_str::<Value>(visible).ok().filter(|value| {
        value.get("schema").and_then(Value::as_str) == Some("hsm.evidence_receipt.v1")
    });
    let selected_reducer = receipt.as_ref().and_then(|value| {
        value
            .get("reducer")
            .and_then(Value::as_str)
            .map(str::to_owned)
    });
    // Count exact quoted lines, rather than a label appearing incidentally in receipt metadata.
    let quotes: Vec<&str> = if let Some(receipt) = &receipt {
        receipt
            .get("exact_quotes")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::trim)
            .collect()
    } else {
        visible.lines().map(str::trim).collect()
    };
    let retained = fixture
        .required_quotes
        .iter()
        .filter(|quote| quotes.contains(&quote.as_str()))
        .count();
    let fallback = receipt.is_none()
        || (task_aware && selected_reducer.as_deref() != Some("task_aware_exact_line_v1"));
    CompressionReducerMeasurement {
        visible_bytes: visible.len(),
        estimated_tokens: visible.len().div_ceil(4),
        verified_receipt: receipt.is_some(),
        selected_reducer,
        fallback,
        retained_required_quotes: retained,
        required_quotes: fixture.required_quotes.len(),
        retained_irrelevant_quotes: fixture
            .irrelevant_quotes
            .iter()
            .filter(|quote| quotes.contains(&quote.as_str()))
            .count(),
        irrelevant_quotes: fixture.irrelevant_quotes.len(),
        reduction_and_verification_microseconds: elapsed,
    }
}

fn totals<'a>(
    rows: impl Iterator<Item = &'a CompressionReducerMeasurement>,
) -> CompressionEvalTotals {
    rows.fold(
        CompressionEvalTotals {
            visible_bytes: 0,
            estimated_tokens: 0,
            retained_required_quotes: 0,
            required_quotes: 0,
            fallback_count: 0,
        },
        |mut total, row| {
            total.visible_bytes += row.visible_bytes;
            total.estimated_tokens += row.estimated_tokens;
            total.retained_required_quotes += row.retained_required_quotes;
            total.required_quotes += row.required_quotes;
            total.fallback_count += usize::from(row.fallback);
            total
        },
    )
}

/// Frozen synthetic observations with relevant evidence away from the preview edges.
/// Goals change on identical source bytes in the two goal-change fixtures.
#[must_use]
pub fn builtin_task_aware_compression_fixtures() -> Vec<CompressionEvalFixture> {
    let padding = "// unrelated rendering helper documentation without diagnostics\n".repeat(80);
    let rust_deadline = "let deadline = request_started + timeout;";
    let rust_cancel = "cancel_token.cancel();";
    let rust_source = format!("{padding}fn enforce_deadline(timeout: Duration) {{\n    {rust_deadline}\n    if now >= deadline {{\n        {rust_cancel}\n    }}\n}}\n{padding}");
    let ts_deadline = "const deadline = requestStarted + timeoutMs;";
    let ts_cancel = "controller.abort();";
    let ts_source = format!("{padding}function enforceDeadline(timeoutMs: number) {{\n  {ts_deadline}\n  if (Date.now() >= deadline) {{\n    {ts_cancel}\n  }}\n}}\n{padding}");
    let failure = "assertion failed: timeout cancellation did not stop the worker";
    let summary = "test result: FAILED. 17 passed; 1 failed";
    let warnings = (0..12)
        .map(|index| format!("warning: unused rendering helper {index}\n"))
        .collect::<String>();
    let log = format!("{padding}{warnings}{failure}\n{summary}\n{padding}");
    let deadline_match = "src/timeout.rs:42:let deadline = request_started + timeout;";
    let cancel_match = "src/timeout.rs:45:cancel_token.cancel();";
    let grep = format!("{padding}{deadline_match}\n{cancel_match}\n{padding}");
    let timeout_line = "let timeout_deadline = request_started + timeout;";
    let cache_line = "cache.evict_expired(now);";
    let changed = format!("{padding}fn enforce_timeout() {{\n    {timeout_line}\n}}\n{}fn expire_cache() {{\n    {cache_line}\n}}\n{padding}", padding.repeat(2));
    let fixture = |id: &str,
                   source: String,
                   goal: &str,
                   tool: &str,
                   arguments: Value,
                   succeeded: bool,
                   labels: Vec<&str>| CompressionEvalFixture {
        id: id.into(),
        source,
        task_goal: goal.into(),
        tool_name: tool.into(),
        tool_arguments: arguments,
        succeeded,
        required_quotes: labels.into_iter().map(str::to_owned).collect(),
        irrelevant_quotes: Vec::new(),
    };
    let mut fixtures = vec![
        fixture(
            "rust-middle-source",
            rust_source,
            "Investigate timeout deadline cancellation",
            "read_file",
            serde_json::json!({"path":"src/timeout.rs"}),
            true,
            vec![rust_deadline, rust_cancel],
        ),
        fixture(
            "typescript-middle-source",
            ts_source,
            "Investigate timeout deadline abort controller",
            "read_file",
            serde_json::json!({"path":"src/timeout.ts"}),
            true,
            vec![ts_deadline, ts_cancel],
        ),
        fixture(
            "failure-after-warnings",
            log,
            "Diagnose timeout cancellation test failure",
            "shell",
            serde_json::json!({"command":"cargo test timeout"}),
            false,
            vec![failure, summary],
        ),
        fixture(
            "grep-middle-output",
            grep,
            "Find deadline and cancellation implementations",
            "grep",
            serde_json::json!({"pattern":"deadline|cancel"}),
            true,
            vec![deadline_match, cancel_match],
        ),
        fixture(
            "goal-timeout",
            changed.clone(),
            "Locate timeout deadline calculation",
            "read_file",
            serde_json::json!({"path":"src/lifecycle.rs"}),
            true,
            vec![timeout_line],
        ),
        fixture(
            "goal-cache",
            changed,
            "Locate cache evict expired implementation",
            "read_file",
            serde_json::json!({"path":"src/lifecycle.rs"}),
            true,
            vec![cache_line],
        ),
        fixture(
            "no-goal-match",
            padding.repeat(3),
            "Find database transaction rollback",
            "read_file",
            serde_json::json!({"path":"src/misc.rs"}),
            true,
            vec![],
        ),
    ];
    fixtures[4].irrelevant_quotes = vec![cache_line.into()];
    fixtures[5].irrelevant_quotes = vec![timeout_line.into()];
    fixtures
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn task_aware_projection_retains_middle_source_evidence_baseline_omits() {
        let report = evaluate_task_aware_compression(
            &builtin_task_aware_compression_fixtures(),
            CompressionEvalBudget::default(),
        )
        .await
        .expect("paired fixture evaluation");
        for id in [
            "rust-middle-source",
            "typescript-middle-source",
            "grep-middle-output",
            "goal-timeout",
            "goal-cache",
        ] {
            let row = report.fixtures.iter().find(|row| row.id == id).unwrap();
            assert_eq!(
                row.task_aware.retained_required_quotes, row.task_aware.required_quotes,
                "task-aware receipt must retain all labeled evidence in {id}"
            );
            assert!(
                row.task_aware.retained_required_quotes > row.baseline.retained_required_quotes,
                "baseline must omit middle-source evidence in {id}"
            );
            assert!(
                row.task_aware.verified_receipt,
                "{id} must cross receipt verification"
            );
            assert_eq!(
                row.task_aware.retained_irrelevant_quotes, 0,
                "goal-specific selection must omit labeled irrelevant evidence in {id}"
            );
        }
    }

    #[tokio::test]
    async fn paired_evaluation_checks_original_recall_and_no_match_fallback() {
        let report = evaluate_task_aware_compression(
            &builtin_task_aware_compression_fixtures(),
            CompressionEvalBudget::default(),
        )
        .await
        .expect("paired fixture evaluation");
        assert!(
            report
                .fixtures
                .iter()
                .all(|row| row.original_recalled_and_digest_verified),
            "every oversized fixture must recall its complete original with digest verification"
        );
        let no_match = report
            .fixtures
            .iter()
            .find(|row| row.id == "no-goal-match")
            .unwrap();
        assert!(
            no_match.task_aware.fallback,
            "unmatched neutral observations must use the current fallback"
        );
        assert_eq!(
            no_match.baseline.visible_bytes,
            no_match.task_aware.visible_bytes
        );
        let failure = report
            .fixtures
            .iter()
            .find(|row| row.id == "failure-after-warnings")
            .unwrap();
        assert_eq!(
            failure.task_aware.retained_required_quotes, 2,
            "failed command evidence and summary must survive distracting warnings"
        );
        assert_eq!(
            failure.baseline.retained_required_quotes, 0,
            "fixture must expose current first-eight-diagnostics limitation"
        );
    }

    #[tokio::test]
    async fn evaluation_rejects_invalid_labels_without_emitting_source() {
        let mut fixtures = builtin_task_aware_compression_fixtures();
        fixtures[0].required_quotes.push("invented evidence".into());
        let error = evaluate_task_aware_compression(&fixtures, CompressionEvalBudget::default())
            .await
            .expect_err("invalid labels must not count as retained evidence");
        assert!(error.contains("label absent"));
        assert!(!error.contains(&fixtures[0].source));
    }
}
