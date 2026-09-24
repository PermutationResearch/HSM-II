//! Pure projection of the operator-readable contract that governed one run.
//!
//! The durable ledgers remain authoritative. This module only composes their
//! already-persisted policy and consumption evidence into one small read-model
//! interface; it never admits work, changes a budget, or settles a run.

use serde::Serialize;
use serde_json::Value;

use super::{EvidenceRef, StoryBlocker};
use crate::company_os::run_status::RunStatus;

const EFFECTIVE_RUN_CONTRACT_SCHEMA: &str = "hsm.company_os.effective_run_contract.v1";

#[derive(Debug, Serialize)]
pub(super) struct EffectiveRunContract {
    schema: &'static str,
    authority: &'static str,
    limits: EffectiveRunLimits,
    consumption: EffectiveRunConsumption,
    terminal: EffectiveRunTerminal,
}

#[derive(Debug, Serialize)]
struct EffectiveRunLimits {
    available: bool,
    work_mode: Option<String>,
    worker_lane: Option<String>,
    max_context_chars: Option<u64>,
    max_tool_calls: Option<u64>,
    max_evidence_items: Option<u64>,
    require_evidence_artifact: Option<bool>,
    max_ralph_iterations: Option<u64>,
    monthly_spend_cents: Option<i64>,
    sources: Vec<&'static str>,
}

#[derive(Debug, Serialize)]
struct EffectiveRunConsumption {
    tool_calls: i64,
    retries: i64,
    subagent_spawns: i64,
    prompt_tokens: Option<i64>,
    cached_input_tokens: Option<i64>,
    cache_creation_input_tokens: Option<i64>,
    completion_tokens: Option<i64>,
    total_tokens: Option<i64>,
    cost_usd: Option<f64>,
    sources: [&'static str; 3],
}

#[derive(Debug, Serialize)]
struct EffectiveRunTerminal {
    code: &'static str,
    label: &'static str,
    status: &'static str,
    terminal: bool,
    detail_code: Option<String>,
    source: &'static str,
    evidence_refs: Vec<EvidenceRef>,
}

pub(super) struct EffectiveRunEvidence<'a> {
    pub status: RunStatus,
    pub turn_plan: &'a Value,
    pub execution_policy: &'a Value,
    pub usage: &'a Value,
    pub tool_call_total: i64,
    pub retry_total: i64,
    pub subagent_total: i64,
    pub blocker: Option<&'a StoryBlocker>,
    pub last_error: Option<&'a Value>,
    pub run_ref: &'a EvidenceRef,
}

pub(super) fn project_effective_run_contract(
    evidence: EffectiveRunEvidence<'_>,
) -> EffectiveRunContract {
    let context_budget = evidence
        .turn_plan
        .get("context_budget")
        .unwrap_or(&Value::Null);
    let mut sources = Vec::new();
    if evidence.turn_plan.is_object()
        && !evidence.turn_plan.as_object().is_some_and(|v| v.is_empty())
    {
        sources.push("agent_runs.meta.turn_plan");
    }
    if evidence.execution_policy.is_object()
        && !evidence
            .execution_policy
            .as_object()
            .is_some_and(|value| value.is_empty())
    {
        sources.push("agent_runs.meta.execution_envelope_evidence");
    }

    let limits = EffectiveRunLimits {
        available: !sources.is_empty(),
        work_mode: string_field(evidence.turn_plan, &["work_mode"]),
        worker_lane: string_field(evidence.execution_policy, &["worker_lane"]),
        max_context_chars: unsigned_field(
            context_budget,
            &["maxContextChars", "max_context_chars"],
        ),
        max_tool_calls: unsigned_field(context_budget, &["maxToolCalls", "max_tool_calls"]),
        max_evidence_items: unsigned_field(
            context_budget,
            &["maxEvidenceItems", "max_evidence_items"],
        ),
        require_evidence_artifact: bool_field(
            context_budget,
            &["requireEvidenceArtifact", "require_evidence_artifact"],
        ),
        max_ralph_iterations: unsigned_field(
            evidence.execution_policy,
            &["ralph_iterations", "max_ralph_iterations"],
        ),
        monthly_spend_cents: signed_field(
            evidence.execution_policy,
            &["budget_monthly_cents", "monthly_spend_cents"],
        ),
        sources,
    };

    let consumption = EffectiveRunConsumption {
        tool_calls: evidence.tool_call_total.max(0),
        retries: evidence.retry_total.max(0),
        subagent_spawns: evidence.subagent_total.max(0),
        prompt_tokens: signed_field(evidence.usage, &["prompt_tokens"]),
        cached_input_tokens: signed_field(evidence.usage, &["cached_input_tokens"]),
        cache_creation_input_tokens: signed_field(evidence.usage, &["cache_creation_input_tokens"]),
        completion_tokens: signed_field(evidence.usage, &["completion_tokens"]),
        total_tokens: signed_field(evidence.usage, &["total_tokens"]),
        cost_usd: finite_non_negative_number(evidence.usage.get("cost_usd")),
        sources: [
            "run_execution_events",
            "llm_gateway_events",
            "company_os_subagent_spawns",
        ],
    };

    EffectiveRunContract {
        schema: EFFECTIVE_RUN_CONTRACT_SCHEMA,
        authority: "server_projection_of_durable_run_evidence",
        limits,
        consumption,
        terminal: terminal_reason(evidence),
    }
}

fn terminal_reason(evidence: EffectiveRunEvidence<'_>) -> EffectiveRunTerminal {
    let blocker_code = evidence.blocker.map(|blocker| blocker.code);
    let (code, label) = match (evidence.status, blocker_code) {
        (RunStatus::Success, _) => ("completed", "Run completed"),
        (RunStatus::Error, _) => ("failed", "Run failed"),
        (RunStatus::Cancelled, _) => ("cancelled", "Run cancelled"),
        (RunStatus::Waiting, Some("approval_pending")) => {
            ("approval_required", "Approval required")
        }
        (RunStatus::Waiting, Some("human_required")) => {
            ("human_required", "Human attention required")
        }
        (RunStatus::Waiting, Some("task_dependency")) => {
            ("task_dependency", "Blocked by task dependency")
        }
        (RunStatus::Waiting, _) => ("operator_handoff", "Handed off to operator"),
        (RunStatus::Deferred, Some("wait_condition")) => {
            ("durable_wait", "Waiting on durable condition")
        }
        (RunStatus::Deferred, _) => ("deferred", "Run deferred"),
        (RunStatus::SettlementPending, _) => ("settlement_pending", "Canonical settlement pending"),
        (RunStatus::Running, _) => ("in_progress", "Run in progress"),
        (RunStatus::Idle, _) => ("not_started", "Run not started"),
    };
    let mut evidence_refs = vec![evidence.run_ref.clone()];
    if let Some(blocker) = evidence.blocker {
        evidence_refs.extend(blocker.evidence_refs.iter().cloned());
    }
    let (detail_code, detail_ref) = if evidence.status == RunStatus::Error {
        error_detail(evidence.last_error)
    } else {
        (None, None)
    };
    if let Some(detail_ref) = detail_ref {
        evidence_refs.push(detail_ref);
    }
    let has_error_detail = detail_code.is_some();
    evidence_refs.sort_by(|left, right| {
        (left.kind, left.id.as_str(), left.event_seq).cmp(&(
            right.kind,
            right.id.as_str(),
            right.event_seq,
        ))
    });
    evidence_refs.dedup_by(|left, right| {
        left.kind == right.kind && left.id == right.id && left.event_seq == right.event_seq
    });

    EffectiveRunTerminal {
        code,
        label,
        status: evidence.status.as_str(),
        terminal: evidence.status.is_finished(),
        detail_code,
        source: if evidence.status == RunStatus::Error && has_error_detail {
            "agent_runs.status+run_execution_events.error_code"
        } else if evidence.blocker.is_some() {
            "agent_runs.status+durable_blocker"
        } else {
            "agent_runs.status"
        },
        evidence_refs,
    }
}

fn error_detail(value: Option<&Value>) -> (Option<String>, Option<EvidenceRef>) {
    let Some(value) = value else {
        return (None, None);
    };
    let detail_code = bounded_code(value.get("error_code").and_then(Value::as_str));
    let evidence_ref = detail_code.as_ref().and_then(|_| {
        value
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(|id| EvidenceRef {
                kind: "run_execution_event",
                id: id.to_owned(),
                event_seq: value.get("event_seq").and_then(Value::as_i64),
            })
    });
    (detail_code, evidence_ref)
}

fn field<'a>(value: &'a Value, names: &[&str]) -> Option<&'a Value> {
    names.iter().find_map(|name| value.get(*name))
}

fn string_field(value: &Value, names: &[&str]) -> Option<String> {
    field(value, names)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.chars().take(128).collect())
}

fn unsigned_field(value: &Value, names: &[&str]) -> Option<u64> {
    field(value, names).and_then(|value| {
        value
            .as_u64()
            .or_else(|| value.as_i64().and_then(|number| u64::try_from(number).ok()))
    })
}

fn signed_field(value: &Value, names: &[&str]) -> Option<i64> {
    field(value, names)
        .and_then(Value::as_i64)
        .filter(|number| *number >= 0)
}

fn bool_field(value: &Value, names: &[&str]) -> Option<bool> {
    field(value, names).and_then(Value::as_bool)
}

fn finite_non_negative_number(value: Option<&Value>) -> Option<f64> {
    value
        .and_then(Value::as_f64)
        .filter(|number| number.is_finite() && *number >= 0.0)
}

fn bounded_code(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.chars().take(128).collect())
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use uuid::Uuid;

    use super::*;

    fn run_ref() -> EvidenceRef {
        EvidenceRef::new("agent_run", Uuid::new_v4())
    }

    #[test]
    fn projects_persisted_limits_and_exact_consumption_without_prompt_content() {
        let run_ref = run_ref();
        let contract = project_effective_run_contract(EffectiveRunEvidence {
            status: RunStatus::Success,
            turn_plan: &json!({
                "work_mode":"repo_diagnosis",
                "context_budget":{
                    "maxContextChars":8000,
                    "maxToolCalls":8,
                    "maxEvidenceItems":6,
                    "requireEvidenceArtifact":true
                }
            }),
            execution_policy: &json!({
                "worker_lane":"worker_full",
                "ralph_iterations":2,
                "budget_monthly_cents":5000
            }),
            usage: &json!({
                "prompt_tokens":100,
                "cached_input_tokens":40,
                "cache_creation_input_tokens":5,
                "completion_tokens":25,
                "total_tokens":125,
                "cost_usd":0.04
            }),
            tool_call_total: 3,
            retry_total: 1,
            subagent_total: 2,
            blocker: None,
            last_error: Some(&json!({
                "id":Uuid::new_v4(),
                "event_seq":4,
                "error_code":"recovered_transient_error"
            })),
            run_ref: &run_ref,
        });
        let value = serde_json::to_value(contract).unwrap();
        assert_eq!(value["limits"]["max_tool_calls"], 8);
        assert_eq!(value["limits"]["worker_lane"], "worker_full");
        assert_eq!(value["consumption"]["tool_calls"], 3);
        assert_eq!(value["consumption"]["cached_input_tokens"], 40);
        assert_eq!(value["consumption"]["cache_creation_input_tokens"], 5);
        assert_eq!(value["consumption"]["retries"], 1);
        assert_eq!(value["terminal"]["code"], "completed");
        assert_eq!(value["terminal"]["terminal"], true);
        assert_eq!(value["terminal"]["detail_code"], Value::Null);
        // `blocker: None` above, so the projection falls through to the plain
        // status source; `+durable_blocker` is what the *blocked* case yields.
        assert_eq!(value["terminal"]["source"], "agent_runs.status");
        assert!(!value.to_string().contains("prompt_raw"));
    }

    #[test]
    fn terminal_reason_uses_canonical_status_and_exact_blocker() {
        let run_ref = run_ref();
        let approval_ref = EvidenceRef::new("approval_request", Uuid::new_v4());
        let blocker = StoryBlocker {
            code: "approval_pending",
            label: "approval".into(),
            evidence_refs: vec![approval_ref.clone()],
        };
        let contract = project_effective_run_contract(EffectiveRunEvidence {
            status: RunStatus::Waiting,
            turn_plan: &json!({}),
            execution_policy: &json!({}),
            usage: &json!({}),
            tool_call_total: 0,
            retry_total: 0,
            subagent_total: 0,
            blocker: Some(&blocker),
            last_error: None,
            run_ref: &run_ref,
        });
        let value = serde_json::to_value(contract).unwrap();
        assert_eq!(value["terminal"]["code"], "approval_required");
        assert_eq!(
            value["terminal"]["source"],
            "agent_runs.status+durable_blocker"
        );
        assert_eq!(
            value["terminal"]["evidence_refs"].as_array().unwrap().len(),
            2
        );
    }

    #[test]
    fn failure_detail_is_bounded_but_never_overrides_failed_status() {
        let run_ref = run_ref();
        let detail = "x".repeat(200);
        let error_id = Uuid::new_v4();
        let contract = project_effective_run_contract(EffectiveRunEvidence {
            status: RunStatus::Error,
            turn_plan: &Value::Null,
            execution_policy: &Value::Null,
            usage: &Value::Null,
            tool_call_total: -4,
            retry_total: -2,
            subagent_total: -1,
            blocker: None,
            last_error: Some(&json!({
                "id":error_id,
                "event_seq":12,
                "error_code":detail
            })),
            run_ref: &run_ref,
        });
        let value = serde_json::to_value(contract).unwrap();
        assert_eq!(value["terminal"]["code"], "failed");
        assert_eq!(
            value["terminal"]["detail_code"].as_str().unwrap().len(),
            128
        );
        assert_eq!(
            value["terminal"]["evidence_refs"][1]["id"],
            error_id.to_string()
        );
        assert_eq!(value["terminal"]["evidence_refs"][1]["event_seq"], 12);
        assert_eq!(value["consumption"]["tool_calls"], 0);
        assert_eq!(value["limits"]["available"], false);
    }
}
