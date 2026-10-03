//! Dynamic workflow planning — shared between tools, HTTP, and future NIF adapters.
//!
//! NIF contract: `dynamic_workflow_plan/2`, `dynamic_workflow_record/2`
//! → `#[rustler::nif(schedule = "DirtyCpu")]` when BEAM path is enabled.

use company_os_core::workflow_definition::{WORKFLOW_DEFINITION_SCHEMA_V2, WorkflowDefinition};
use serde::{Deserialize, Deserializer, Serialize, de::Error as _};
use serde_json::{Value, json};

const DYNAMIC_WORKFLOW_SCHEMA_V1: &str = "hsm.company_os.dynamic_workflow.v1";
const WORKFLOW_PLAN_ARTIFACT_KIND: &str = "workflow_plan";

pub fn dynamic_workflow_pattern(goal: &str, explicit: Option<&str>, items: usize) -> String {
    if let Some(p) = explicit {
        match p.trim() {
            "classify_and_act"
            | "fan_out_and_synthesize"
            | "adversarial_verification"
            | "generate_and_filter"
            | "tournament"
            | "loop_until_done"
            | "triage_quarantine"
            | "lightweight_eval" => return p.trim().to_string(),
            _ => {}
        }
    }
    let g = goal.to_lowercase();
    if g.contains("verify") || g.contains("review") || g.contains("claim") {
        "adversarial_verification".to_string()
    } else if g.contains("triage") || g.contains("queue") || g.contains("support") {
        "triage_quarantine".to_string()
    } else if g.contains("rank") || g.contains("sort") || g.contains("top ") || items > 20 {
        "tournament".to_string()
    } else if g.contains("brainstorm") || g.contains("name") || g.contains("options") {
        "generate_and_filter".to_string()
    } else if g.contains("until") || g.contains("loop") || g.contains("recurring") {
        "loop_until_done".to_string()
    } else if items > 3 {
        "fan_out_and_synthesize".to_string()
    } else {
        "classify_and_act".to_string()
    }
}

pub fn dynamic_workflow_steps(pattern: &str, item_count: usize, adversarial: bool) -> Vec<Value> {
    match pattern {
        "fan_out_and_synthesize" => vec![
            json!({"id":"classify","role":"planner","action":"partition inputs and assign bounded work units"}),
            json!({"id":"fan_out","role":"worker_pool","action":"run independent workers with isolated context", "max_units": item_count.max(1)}),
            json!({"id":"synthesize","role":"synthesizer","action":"merge structured outputs into one artifact"}),
            json!({"id":"verify","role":"verifier","action":"check evidence, conflicts, and terminal outcome"}),
        ],
        "adversarial_verification" => vec![
            json!({"id":"claim_extract","role":"planner","action":"extract claims/findings/rules to verify"}),
            json!({"id":"verify_each","role":"verifier_pool","action":"verify each claim against source evidence"}),
            json!({"id":"challenge","role":"skeptic","action":"look for unsupported claims and self-preferential bias"}),
            json!({"id":"final_artifact","role":"synthesizer","action":"return only verified claims plus uncertainty"}),
        ],
        "generate_and_filter" => vec![
            json!({"id":"generate","role":"generator_pool","action":"produce diverse candidates"}),
            json!({"id":"dedupe","role":"classifier","action":"deduplicate and cluster candidates"}),
            json!({"id":"filter","role":"grader","action":"score candidates against rubric"}),
            json!({"id":"select","role":"synthesizer","action":"return top candidates with rationale"}),
        ],
        "tournament" => vec![
            json!({"id":"seed","role":"planner","action":"define bracket and pairwise rubric"}),
            json!({"id":"compare","role":"judge_pool","action":"run pairwise comparative judgments"}),
            json!({"id":"audit","role":"verifier","action":"spot-check bracket winners for evidence quality"}),
            json!({"id":"winner","role":"synthesizer","action":"return ranked winners and next decision"}),
        ],
        "loop_until_done" => vec![
            json!({"id":"state","role":"planner","action":"define measurable stop condition"}),
            json!({"id":"iterate","role":"worker","action":"run one bounded pass and record delta"}),
            json!({"id":"check_stop","role":"verifier","action":"stop when no new findings/errors remain"}),
            json!({"id":"handoff","role":"synthesizer","action":"write terminal outcome and residual risk"}),
        ],
        "triage_quarantine" => vec![
            json!({"id":"read_untrusted","role":"quarantined_classifier","action":"classify untrusted items without privileged tools"}),
            json!({"id":"dedupe","role":"classifier","action":"deduplicate against existing tasks"}),
            json!({"id":"act","role":"privileged_operator","action":"create/update/escalate only after quarantine output"}),
            json!({"id":"audit","role":"verifier","action":"check false positives and human gates"}),
        ],
        "lightweight_eval" => vec![
            json!({"id":"rubric","role":"planner","action":"write the scoring rubric and held-out examples"}),
            json!({"id":"run","role":"worker_pool","action":"run candidates on bounded examples"}),
            json!({"id":"grade","role":"grader","action":"score artifacts, evidence, and terminal outcomes"}),
            json!({"id":"promote","role":"promotion_gate","action":"promote only repeated successful traces"}),
        ],
        _ => {
            let mut steps = vec![
                json!({"id":"classify","role":"classifier","action":"decide if workflow is needed and choose lane"}),
                json!({"id":"act","role":"worker","action":"perform the smallest useful bounded action"}),
                json!({"id":"artifact","role":"synthesizer","action":"produce typed artifact with terminal_outcome"}),
            ];
            if adversarial {
                steps.push(json!({"id":"verify","role":"verifier","action":"adversarially check output against rubric"}));
            }
            steps
        }
    }
}

#[derive(Debug, Clone)]
pub struct DynamicWorkflowPlanRequest {
    pub workflow_id: String,
    pub created_at: String,
    pub goal: String,
    pub pattern: Option<String>,
    pub items: Vec<Value>,
    pub adversarial: Option<bool>,
    pub quarantine: Option<bool>,
    pub token_budget: Option<u32>,
    pub agent_budget: Option<u32>,
    pub iteration_budget: Option<u32>,
    pub dri: Option<String>,
    pub rubric: Option<Value>,
    pub use_ephemeral_sessions: Option<bool>,
    pub metadata: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DynamicWorkflowBudgetsV1 {
    pub token_budget: u32,
    pub max_agents: u32,
    pub max_iterations: u32,
    pub item_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DynamicWorkflowRuntimeV1 {
    pub default_lane: String,
    pub structured_concurrency: String,
    pub asupersync_status: String,
    pub use_ephemeral_sessions: bool,
    pub snapshot_tool: String,
    pub session_tool: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DynamicWorkflowSafetyV1 {
    pub quarantine_untrusted_inputs: bool,
    pub adversarial_verification: bool,
    pub no_auto_swarm: bool,
    pub human_gate_required_for_destructive_actions: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DynamicWorkflowStepV1 {
    pub id: String,
    pub role: String,
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_units: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DynamicWorkflowArtifactRequirementsV1 {
    pub evidence_required: bool,
    pub final_schema_required: bool,
    pub promotion_gate: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DynamicWorkflowPlanV1 {
    schema: String,
    artifact_kind: String,
    pub workflow_id: String,
    pub goal: String,
    pub pattern: String,
    pub dri: String,
    pub budgets: DynamicWorkflowBudgetsV1,
    pub runtime: DynamicWorkflowRuntimeV1,
    pub safety: DynamicWorkflowSafetyV1,
    pub steps: Vec<DynamicWorkflowStepV1>,
    pub stop_conditions: Vec<String>,
    pub artifact_requirements: DynamicWorkflowArtifactRequirementsV1,
    pub rubric: Value,
    pub items: Vec<Value>,
    pub metadata: Value,
    pub created_at: String,
    pub terminal_outcome: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawArtifactRequirementsV1 {
    Canonical(DynamicWorkflowArtifactRequirementsV1),
    Legacy(Vec<String>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDynamicWorkflowPlanV1 {
    schema: String,
    artifact_kind: String,
    #[serde(default)]
    workflow_id: Option<String>,
    goal: String,
    pattern: String,
    dri: String,
    #[serde(default)]
    budgets: Option<DynamicWorkflowBudgetsV1>,
    #[serde(default)]
    runtime: Option<DynamicWorkflowRuntimeV1>,
    #[serde(default)]
    safety: Option<DynamicWorkflowSafetyV1>,
    steps: Vec<DynamicWorkflowStepV1>,
    #[serde(default)]
    stop_conditions: Vec<String>,
    #[serde(default)]
    artifact_requirements: Option<RawArtifactRequirementsV1>,
    #[serde(default)]
    rubric: Option<Value>,
    #[serde(default)]
    items: Vec<Value>,
    #[serde(default)]
    metadata: Option<Value>,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    terminal_outcome: Option<String>,
    #[serde(default)]
    token_budget: Option<u32>,
    #[serde(default)]
    agent_budget: Option<u32>,
    #[serde(default)]
    iteration_budget: Option<u32>,
    #[serde(default)]
    quarantine: Option<bool>,
    #[serde(default)]
    adversarial_verification: Option<bool>,
    #[serde(default)]
    asupersync_status: Option<String>,
}

impl<'de> Deserialize<'de> for DynamicWorkflowPlanV1 {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = RawDynamicWorkflowPlanV1::deserialize(deserializer)?;
        let item_count = raw.items.len();
        let budgets = raw.budgets.unwrap_or(DynamicWorkflowBudgetsV1 {
            token_budget: raw.token_budget.unwrap_or(10_000),
            max_agents: raw.agent_budget.unwrap_or(3),
            max_iterations: raw.iteration_budget.unwrap_or(3),
            item_count,
        });
        let runtime = raw.runtime.unwrap_or(DynamicWorkflowRuntimeV1 {
            default_lane: "hsm_native_worker".to_owned(),
            structured_concurrency: "rust_tokio_current".to_owned(),
            asupersync_status: raw
                .asupersync_status
                .unwrap_or_else(|| "optional_future_lane_not_dependency".to_owned()),
            use_ephemeral_sessions: item_count > 1,
            snapshot_tool: "company_snapshot_session_run".to_owned(),
            session_tool: "company_workspace_session_run".to_owned(),
        });
        let safety = raw.safety.unwrap_or(DynamicWorkflowSafetyV1 {
            quarantine_untrusted_inputs: raw.quarantine.unwrap_or(false),
            adversarial_verification: raw.adversarial_verification.unwrap_or(false),
            no_auto_swarm: true,
            human_gate_required_for_destructive_actions: true,
        });
        let artifact_requirements = match raw.artifact_requirements {
            Some(RawArtifactRequirementsV1::Canonical(requirements)) => requirements,
            Some(RawArtifactRequirementsV1::Legacy(requirements)) => {
                let _ = requirements;
                default_artifact_requirements_v1()
            }
            None => default_artifact_requirements_v1(),
        };
        let plan = Self {
            schema: raw.schema,
            artifact_kind: raw.artifact_kind,
            workflow_id: raw
                .workflow_id
                .unwrap_or_else(|| "legacy-dynamic-workflow".to_owned()),
            goal: raw.goal,
            pattern: raw.pattern,
            dri: raw.dri,
            budgets,
            runtime,
            safety,
            steps: raw.steps,
            stop_conditions: raw.stop_conditions,
            artifact_requirements,
            rubric: raw.rubric.unwrap_or(Value::Null),
            items: raw.items,
            metadata: raw.metadata.unwrap_or_else(|| json!({})),
            created_at: raw
                .created_at
                .unwrap_or_else(|| "1970-01-01T00:00:00Z".to_owned()),
            terminal_outcome: raw.terminal_outcome.unwrap_or_else(|| "success".to_owned()),
        };
        validate_dynamic_workflow_plan_v1(&plan).map_err(D::Error::custom)?;
        Ok(plan)
    }
}

fn default_artifact_requirements_v1() -> DynamicWorkflowArtifactRequirementsV1 {
    DynamicWorkflowArtifactRequirementsV1 {
        evidence_required: true,
        final_schema_required: true,
        promotion_gate: "repeated successful cheap-graded traces only".to_owned(),
    }
}

fn typed_dynamic_workflow_steps(
    pattern: &str,
    item_count: usize,
    adversarial: bool,
) -> Vec<DynamicWorkflowStepV1> {
    dynamic_workflow_steps(pattern, item_count, adversarial)
        .into_iter()
        .map(|step| serde_json::from_value(step).expect("static dynamic workflow step is valid"))
        .collect()
}

/// Build the canonical v1 workflow-plan artifact without persistence, time, or UUID generation.
pub fn build_dynamic_workflow_plan_v1(req: DynamicWorkflowPlanRequest) -> DynamicWorkflowPlanV1 {
    let pattern = dynamic_workflow_pattern(&req.goal, req.pattern.as_deref(), req.items.len());
    let item_count = req.items.len();
    let adversarial = req.adversarial.unwrap_or(matches!(
        pattern.as_str(),
        "adversarial_verification" | "lightweight_eval" | "tournament"
    ));
    let quarantine = req.quarantine.unwrap_or(pattern == "triage_quarantine");
    DynamicWorkflowPlanV1 {
        schema: DYNAMIC_WORKFLOW_SCHEMA_V1.to_owned(),
        artifact_kind: WORKFLOW_PLAN_ARTIFACT_KIND.to_owned(),
        workflow_id: req.workflow_id,
        goal: req.goal,
        pattern: pattern.clone(),
        dri: req.dri.unwrap_or_else(|| "operator".to_owned()),
        budgets: DynamicWorkflowBudgetsV1 {
            token_budget: req.token_budget.unwrap_or(10_000).clamp(1_000, 100_000),
            max_agents: req.agent_budget.unwrap_or(3).clamp(1, 8),
            max_iterations: req.iteration_budget.unwrap_or(3).clamp(1, 10),
            item_count,
        },
        runtime: DynamicWorkflowRuntimeV1 {
            default_lane: "hsm_native_worker".to_owned(),
            structured_concurrency: "rust_tokio_current".to_owned(),
            asupersync_status: "optional_future_lane_not_dependency".to_owned(),
            use_ephemeral_sessions: req.use_ephemeral_sessions.unwrap_or(item_count > 1),
            snapshot_tool: "company_snapshot_session_run".to_owned(),
            session_tool: "company_workspace_session_run".to_owned(),
        },
        safety: DynamicWorkflowSafetyV1 {
            quarantine_untrusted_inputs: quarantine,
            adversarial_verification: adversarial,
            no_auto_swarm: true,
            human_gate_required_for_destructive_actions: true,
        },
        steps: typed_dynamic_workflow_steps(&pattern, item_count, adversarial),
        stop_conditions: vec![
            "terminal_outcome is success, needs_human, blocked, tool_error, or timeout".to_owned(),
            "budget exhausted".to_owned(),
            "no new verified findings".to_owned(),
            "human gate required".to_owned(),
        ],
        artifact_requirements: default_artifact_requirements_v1(),
        rubric: req.rubric.unwrap_or(Value::Null),
        items: req.items,
        metadata: req.metadata,
        created_at: req.created_at,
        terminal_outcome: "success".to_owned(),
    }
}

/// Compatibility wrapper for native and HTTP adapters that still consume JSON values.
pub fn dynamic_workflow_plan_inner(req: DynamicWorkflowPlanRequest) -> Value {
    serde_json::to_value(build_dynamic_workflow_plan_v1(req))
        .expect("DynamicWorkflowPlanV1 always serializes")
}

fn non_empty(value: &str, field: &str) -> Result<(), String> {
    if value.trim().is_empty() {
        Err(format!("{field} must not be empty"))
    } else {
        Ok(())
    }
}

fn validate_dynamic_workflow_plan_v1(plan: &DynamicWorkflowPlanV1) -> Result<(), String> {
    if plan.schema != DYNAMIC_WORKFLOW_SCHEMA_V1 {
        return Err(format!("schema must equal `{DYNAMIC_WORKFLOW_SCHEMA_V1}`"));
    }
    if plan.artifact_kind != WORKFLOW_PLAN_ARTIFACT_KIND {
        return Err(format!(
            "artifact_kind must equal `{WORKFLOW_PLAN_ARTIFACT_KIND}`"
        ));
    }
    non_empty(&plan.workflow_id, "workflow_id")?;
    non_empty(&plan.created_at, "created_at")?;
    non_empty(&plan.goal, "goal")?;
    non_empty(&plan.dri, "dri")?;
    if !matches!(
        plan.pattern.as_str(),
        "classify_and_act"
            | "fan_out_and_synthesize"
            | "adversarial_verification"
            | "generate_and_filter"
            | "tournament"
            | "loop_until_done"
            | "triage_quarantine"
            | "lightweight_eval"
    ) {
        return Err(format!(
            "unsupported dynamic workflow pattern `{}`",
            plan.pattern
        ));
    }
    if !(1_000..=100_000).contains(&plan.budgets.token_budget) {
        return Err("budgets.token_budget must be between 1000 and 100000".to_owned());
    }
    if !(1..=8).contains(&plan.budgets.max_agents) {
        return Err("budgets.max_agents must be between 1 and 8".to_owned());
    }
    if !(1..=10).contains(&plan.budgets.max_iterations) {
        return Err("budgets.max_iterations must be between 1 and 10".to_owned());
    }
    if plan.budgets.item_count != plan.items.len() {
        return Err("budgets.item_count must equal items length".to_owned());
    }
    if plan.steps.is_empty() {
        return Err("steps must contain at least one step".to_owned());
    }
    for step in &plan.steps {
        non_empty(&step.id, "step.id")?;
        non_empty(&step.role, "step.role")?;
        non_empty(&step.action, "step.action")?;
    }
    for condition in &plan.stop_conditions {
        non_empty(condition, "stop_conditions entry")?;
    }
    non_empty(
        &plan.artifact_requirements.promotion_gate,
        "artifact_requirements.promotion_gate",
    )?;
    if !matches!(
        plan.terminal_outcome.as_str(),
        "success" | "needs_human" | "blocked" | "tool_error" | "timeout"
    ) {
        return Err("terminal_outcome is not recognized".to_owned());
    }
    Ok(())
}

/// Convert a validated v1 plan to the conservative public v2 workflow contract.
pub fn workflow_definition_from_dynamic_v1(
    plan: &DynamicWorkflowPlanV1,
) -> Result<WorkflowDefinition, String> {
    validate_dynamic_workflow_plan_v1(plan)?;
    let definition = json!({
        "schema": WORKFLOW_DEFINITION_SCHEMA_V2,
        "name": plan.goal,
        "version": 1,
        "tags": ["dynamic-workflow-v1", plan.pattern],
        "driPolicy": plan.dri,
        "budgets": {
            "maxTokens": plan.budgets.token_budget,
            "maxParallelism": plan.budgets.max_agents,
        },
        "root": {
            "kind": "sequence",
            "id": "root",
            "children": plan.steps.iter().map(|step| json!({
                "kind": "task",
                "id": step.id,
                "label": format!("{}: {}", step.role, step.action),
            })).collect::<Vec<_>>(),
        },
    });
    serde_json::from_value(definition)
        .map_err(|error| format!("dynamic workflow v1 cannot convert to v2: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use company_os_core::workflow_definition::{WorkflowNodeKind, WorkflowTreePreview};

    fn request() -> DynamicWorkflowPlanRequest {
        DynamicWorkflowPlanRequest {
            workflow_id: "workflow-fixed".to_owned(),
            created_at: "2026-08-08T12:00:00Z".to_owned(),
            goal: "Verify every launch claim".to_owned(),
            pattern: None,
            items: vec![json!("claim one"), json!({"claim": "two"})],
            adversarial: None,
            quarantine: None,
            token_budget: None,
            agent_budget: None,
            iteration_budget: None,
            dri: Some("launch-owner".to_owned()),
            rubric: Some(json!("Cite primary evidence")),
            use_ephemeral_sessions: None,
            metadata: json!({"source": "unit-test"}),
        }
    }

    #[test]
    fn canonical_builder_owns_defaults_and_schema_shape() {
        let plan = build_dynamic_workflow_plan_v1(request());
        let value = serde_json::to_value(&plan).expect("serialize typed plan");

        assert_eq!(value["schema"], "hsm.company_os.dynamic_workflow.v1");
        assert_eq!(value["artifact_kind"], "workflow_plan");
        assert_eq!(value["workflow_id"], "workflow-fixed");
        assert_eq!(value["created_at"], "2026-08-08T12:00:00Z");
        assert_eq!(value["budgets"]["token_budget"], 10_000);
        assert_eq!(value["budgets"]["max_agents"], 3);
        assert_eq!(value["budgets"]["max_iterations"], 3);
        assert_eq!(value["budgets"]["item_count"], 2);
        assert!(value.get("token_budget").is_none());
        assert_eq!(value["safety"]["adversarial_verification"], true);
        assert_eq!(value["safety"]["quarantine_untrusted_inputs"], false);
        assert_eq!(value["runtime"]["use_ephemeral_sessions"], true);
        assert_eq!(value["terminal_outcome"], "success");
        assert_eq!(plan.items[1], json!({"claim": "two"}));
    }

    #[test]
    fn compatibility_wrapper_serializes_the_canonical_builder() {
        let req = request();
        let expected = serde_json::to_value(build_dynamic_workflow_plan_v1(req.clone()))
            .expect("serialize builder plan");
        assert_eq!(dynamic_workflow_plan_inner(req), expected);
    }

    #[test]
    fn conversion_has_golden_order_ids_labels_dri_and_budgets() {
        let plan = build_dynamic_workflow_plan_v1(request());
        let definition = workflow_definition_from_dynamic_v1(&plan).expect("convert v1");
        let value = serde_json::to_value(&definition).expect("serialize v2");

        assert_eq!(value["schema"], "hsm.company_os.workflow_definition.v2");
        assert_eq!(value["name"], "Verify every launch claim");
        assert_eq!(value["version"], 1);
        assert_eq!(
            value["tags"],
            json!(["dynamic-workflow-v1", "adversarial_verification"])
        );
        assert_eq!(value["driPolicy"], "launch-owner");
        assert_eq!(value["budgets"]["maxTokens"], 10_000);
        assert_eq!(value["budgets"]["maxParallelism"], 3);
        assert_eq!(value["root"]["kind"], "sequence");
        assert_eq!(value["root"]["id"], "root");

        let expected = [
            (
                "claim_extract",
                "planner: extract claims/findings/rules to verify",
            ),
            (
                "verify_each",
                "verifier_pool: verify each claim against source evidence",
            ),
            (
                "challenge",
                "skeptic: look for unsupported claims and self-preferential bias",
            ),
            (
                "final_artifact",
                "synthesizer: return only verified claims plus uncertainty",
            ),
        ];
        for (child, (id, label)) in value["root"]["children"]
            .as_array()
            .expect("children")
            .iter()
            .zip(expected)
        {
            assert_eq!(child["kind"], "task");
            assert_eq!(child["id"], id);
            assert_eq!(child["label"], label);
        }
    }

    #[test]
    fn conversion_is_deterministic_and_ignores_v1_identity_and_time() {
        let first = build_dynamic_workflow_plan_v1(request());
        let mut other_request = request();
        other_request.workflow_id = "another-uuid".to_owned();
        other_request.created_at = "2099-12-31T23:59:59Z".to_owned();
        let second = build_dynamic_workflow_plan_v1(other_request);

        let first_v2 = workflow_definition_from_dynamic_v1(&first).expect("first conversion");
        let repeated = workflow_definition_from_dynamic_v1(&first).expect("repeat conversion");
        let second_v2 = workflow_definition_from_dynamic_v1(&second).expect("second conversion");
        assert_eq!(first_v2, repeated);
        assert_eq!(first_v2, second_v2);
    }

    #[test]
    fn conversion_never_infers_composition_primitives() {
        for pattern in [
            "fan_out_and_synthesize",
            "tournament",
            "loop_until_done",
            "adversarial_verification",
        ] {
            let mut req = request();
            req.pattern = Some(pattern.to_owned());
            let definition =
                workflow_definition_from_dynamic_v1(&build_dynamic_workflow_plan_v1(req))
                    .expect("convert plan");
            let preview = WorkflowTreePreview::from_definition(&definition);
            assert_eq!(preview.kind(), WorkflowNodeKind::Sequence);
            assert!(
                preview
                    .children()
                    .iter()
                    .all(|child| child.kind() == WorkflowNodeKind::Task)
            );
        }
    }

    #[test]
    fn legacy_flat_helper_dialect_normalizes_to_canonical_shape() {
        let legacy = json!({
            "schema": "hsm.company_os.dynamic_workflow.v1",
            "artifact_kind": "workflow_plan",
            "goal": "Classify requests",
            "pattern": "classify_and_act",
            "dri": "operator",
            "token_budget": 12000,
            "agent_budget": 4,
            "iteration_budget": 3,
            "quarantine": false,
            "adversarial_verification": false,
            "items": ["one"],
            "steps": [
                {"id": "classify", "role": "classifier", "action": "classify request"}
            ],
            "stop_conditions": ["terminal artifact produced"],
            "artifact_requirements": ["typed terminal_outcome"]
        });

        let plan: DynamicWorkflowPlanV1 = serde_json::from_value(legacy).expect("normalize legacy");
        let canonical = serde_json::to_value(plan).expect("serialize canonical");
        assert_eq!(canonical["budgets"]["token_budget"], 12_000);
        assert_eq!(canonical["budgets"]["max_agents"], 4);
        assert!(canonical.get("token_budget").is_none());
        assert_eq!(canonical["terminal_outcome"], "success");
    }

    #[test]
    fn invalid_v1_and_duplicate_steps_fail_closed() {
        let canonical = serde_json::to_value(build_dynamic_workflow_plan_v1(request()))
            .expect("serialize canonical plan");

        for (label, mutate) in [
            ("wrong schema", ("schema", json!("other"))),
            ("empty goal", ("goal", json!(""))),
            ("empty steps", ("steps", json!([]))),
        ] {
            let mut value = canonical.clone();
            value[mutate.0] = mutate.1;
            assert!(
                serde_json::from_value::<DynamicWorkflowPlanV1>(value).is_err(),
                "{label} must fail"
            );
        }

        let mut malformed = canonical.clone();
        malformed["steps"][0]["role"] = json!("");
        assert!(serde_json::from_value::<DynamicWorkflowPlanV1>(malformed).is_err());

        let mut duplicate =
            serde_json::from_value::<DynamicWorkflowPlanV1>(canonical).expect("valid typed plan");
        duplicate.steps[1].id = duplicate.steps[0].id.clone();
        assert!(workflow_definition_from_dynamic_v1(&duplicate).is_err());
    }
}
