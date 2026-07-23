//! Mechanical `worker_lite` vs `worker_full` envelopes (budget, tools, audit).

use serde_json::json;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkerLane {
    Lite,
    Full,
}

impl WorkerLane {
    pub fn parse(raw: Option<&str>) -> Self {
        match raw.map(str::trim).map(str::to_lowercase).as_deref() {
            Some("worker_lite" | "lite" | "inspect") => Self::Lite,
            _ => Self::Full,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lite => "worker_lite",
            Self::Full => "worker_full",
        }
    }
}

pub fn rlm_max_steps(lane: WorkerLane) -> usize {
    let env_key = match lane {
        WorkerLane::Lite => "HSM_WORKER_LITE_RLM_MAX_STEPS",
        WorkerLane::Full => "HSM_WORKER_FULL_RLM_MAX_STEPS",
    };
    let default = match lane {
        WorkerLane::Lite => 6,
        WorkerLane::Full => 12,
    };
    std::env::var(env_key)
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|n| *n > 0 && *n <= 30)
        .unwrap_or(default)
}

pub fn hermes_max_turns(lane: WorkerLane, body_turns: Option<u8>) -> u8 {
    if let Some(t) = body_turns.filter(|n| *n > 0) {
        return match lane {
            WorkerLane::Lite => t.min(4),
            WorkerLane::Full => t.min(12),
        };
    }
    match lane {
        WorkerLane::Lite => 4,
        WorkerLane::Full => 8,
    }
}

pub fn worker_lane_policy_markdown(lane: WorkerLane) -> String {
    match lane {
        WorkerLane::Lite => "## Worker lane: inspect (worker_lite)\n\n\
            - **Read-only**: list/search/read/grep/company_* queries that do not mutate state.\n\
            - **Forbidden**: bash, file writes/edits, task creation/update, promotions, credentials, \
              checkout, spawn, or any destructive/edit tool.\n\
            - **Budget**: fewer REPL steps; answer with evidence citations; stop when inspect goal is met.\n\
            - If mutation is required, state that the operator must re-issue as an **execute** turn.\n\n"
            .to_string(),
        WorkerLane::Full => "## Worker lane: execute (worker_full)\n\n\
            - Mutating file/task tools are allowed when justified by task evidence. Bash is usable only when the selected runtime explicitly exposes it; the RLM bridge does not.\n\
            - Prefer `company_task_requires_human` before high-risk writes.\n\
            - Full step budget and audit trail apply.\n\n"
            .to_string(),
    }
}

/// Block obvious mutating tool names in lite lane (executor / REPL guardrail).
pub fn lite_lane_tool_allowed(tool_name: &str) -> bool {
    let t = tool_name.trim().to_lowercase();
    if t.is_empty() {
        return true;
    }
    const BLOCKED: &[&str] = &[
        "bash",
        "write",
        "edit",
        "patch",
        "company_create_task",
        "company_update_task",
        "company_task_requires_human",
        "company_checkout_task",
        "company_spawn",
        "company_promote",
        "company_credentials",
        "company_delete",
    ];
    !BLOCKED.iter().any(|b| t == *b || t.contains(b))
}

pub fn lane_audit_json(lane: WorkerLane) -> serde_json::Value {
    json!({
        "worker_lane": lane.as_str(),
        "rlm_max_steps": rlm_max_steps(lane),
        "hermes_max_turns": hermes_max_turns(lane, None),
        "mutating_tools": lane == WorkerLane::Full,
    })
}
