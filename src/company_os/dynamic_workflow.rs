//! Dynamic workflow planning — shared between tools, HTTP, and future NIF adapters.
//!
//! NIF contract: `dynamic_workflow_plan/2`, `dynamic_workflow_record/2`
//! → `#[rustler::nif(schedule = "DirtyCpu")]` when BEAM path is enabled.

use serde_json::{json, Value};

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
    pub goal: String,
    pub pattern: Option<String>,
    pub items: Vec<String>,
    pub adversarial: bool,
    pub quarantine: bool,
    pub token_budget: Option<u32>,
    pub agent_budget: Option<u32>,
    pub iteration_budget: Option<u32>,
    pub dri: Option<String>,
}

/// Build a typed workflow plan artifact (no persistence).
///
/// NIF: `dynamic_workflow_plan/2` → thin adapter over this function.
pub fn dynamic_workflow_plan_inner(req: DynamicWorkflowPlanRequest) -> Value {
    let pattern = dynamic_workflow_pattern(&req.goal, req.pattern.as_deref(), req.items.len());
    json!({
        "schema": "hsm.company_os.dynamic_workflow.v1",
        "artifact_kind": "workflow_plan",
        "goal": req.goal,
        "pattern": pattern,
        "dri": req.dri.unwrap_or_else(|| "operator".to_string()),
        "token_budget": req.token_budget.unwrap_or(12_000),
        "agent_budget": req.agent_budget.unwrap_or(4),
        "iteration_budget": req.iteration_budget.unwrap_or(3),
        "quarantine": req.quarantine,
        "adversarial_verification": req.adversarial,
        "items": req.items,
        "steps": dynamic_workflow_steps(&pattern, req.items.len(), req.adversarial),
        "stop_conditions": [
            "terminal artifact produced",
            "budget exhausted",
            "human gate required"
        ],
        "artifact_requirements": [
            "typed terminal_outcome",
            "evidence refs where applicable",
            "next operator decision"
        ],
        "asupersync_status": "optional_future_lane_not_dependency",
    })
}
