use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const COMPANY_URI_RESOLUTION_SCHEMA: &str = "company_os.uri_resolution.v1";
pub const LSP_BRIDGE_SCHEMA: &str = "company_os.lsp_bridge_request.v1";
pub const DAP_BRIDGE_SCHEMA: &str = "company_os.dap_bridge_request.v1";
pub const WORKTREE_SWARM_SCHEMA: &str = "company_os.worktree_swarm_plan.v1";
pub const EDIT_PREVIEW_SCHEMA: &str = "company_os.preview_edit.v1";
pub const MEMORY_CHECKPOINT_SCHEMA: &str = "company_os.memory_checkpoint_action.v1";
pub const SUPPORTED_COMPANY_URI_EXAMPLES: &[&str] = &[
    "task://<id>",
    "run://<id>",
    "trace://<id>",
    "evidence://<id>",
    "skill://<slug>",
    "customer://<id>",
    "conflict://<id>",
];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct CompanyUriResolution {
    pub schema: &'static str,
    pub uri: String,
    pub scheme: String,
    pub resource_id: String,
    pub route: String,
    pub evidence_ref: String,
    pub human_label: String,
    pub accepted_by_agentchat: bool,
}

pub fn resolve_company_uri(uri: &str) -> Result<CompanyUriResolution, String> {
    let trimmed = uri.trim();
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return Err("Company OS URI must use scheme://id".to_string());
    };
    let resource_id = rest.trim_matches('/').trim();
    if resource_id.is_empty() {
        return Err("Company OS URI resource id is empty".to_string());
    }
    let (route, label) = match scheme {
        "task" | "bead" => (
            format!("/workspace/issues?focus={resource_id}"),
            format!("Task / bead {resource_id}"),
        ),
        "run" => (
            format!("/workspace/runs/{resource_id}"),
            format!("Run {resource_id}"),
        ),
        "trace" => (
            format!("/workspace/trace?focus={resource_id}"),
            format!("Trace {resource_id}"),
        ),
        "evidence" => (
            format!("/workspace/files?focus={resource_id}&tab=evidence"),
            format!("Evidence {resource_id}"),
        ),
        "skill" => (
            format!("/workspace/playbooks?skill={resource_id}"),
            format!("Skill {resource_id}"),
        ),
        "customer" => (
            format!("/workspace/agents?customer={resource_id}"),
            format!("Customer {resource_id}"),
        ),
        "conflict" => (
            format!("/workspace/review?conflict={resource_id}"),
            format!("Conflict {resource_id}"),
        ),
        other => {
            return Err(format!(
                "unsupported Company OS URI scheme `{other}`; expected task, bead, run, trace, evidence, skill, customer, or conflict"
            ));
        }
    };

    Ok(CompanyUriResolution {
        schema: COMPANY_URI_RESOLUTION_SCHEMA,
        uri: trimmed.to_string(),
        scheme: scheme.to_string(),
        resource_id: resource_id.to_string(),
        route,
        evidence_ref: format!("{scheme}://{resource_id}"),
        human_label: label,
        accepted_by_agentchat: true,
    })
}

pub fn lsp_bridge_request(
    workspace: &str,
    language: &str,
    action: &str,
    file: Option<&str>,
) -> Value {
    json!({
        "schema": LSP_BRIDGE_SCHEMA,
        "workspace": workspace,
        "language": language,
        "action": action,
        "file": file,
        "supportedActions": ["start", "status", "stop", "diagnostics", "hover", "references", "definition", "rename_preview", "code_action"],
        "evidenceKinds": ["diagnostics", "symbol_resolution", "safe_edit_preconditions"],
        "agentchatUtility": "Use before code edits so AgentChat can cite language-server diagnostics instead of only grep output.",
    })
}

pub fn dap_bridge_request(workspace: &str, adapter: &str, action: &str) -> Value {
    json!({
        "schema": DAP_BRIDGE_SCHEMA,
        "workspace": workspace,
        "adapter": adapter,
        "action": action,
        "supportedActions": ["start", "status", "stop", "launch", "attach", "set_breakpoint", "stack_trace", "scopes", "variables", "continue", "step_over", "evaluate"],
        "evidenceKinds": ["breakpoint", "stack", "variables", "runtime_probe"],
        "agentchatUtility": "Use after a failing run or reproduction to inspect live state before claiming self-healing.",
    })
}

pub fn worktree_swarm_plan(task_id: &str, workers: &[String], base_branch: &str) -> Value {
    let workers = workers
        .iter()
        .filter(|w| !w.trim().is_empty())
        .map(|worker| {
            json!({
                "worker": worker,
                "worktree": format!(".hsmii/worktrees/{task_id}/{worker}"),
                "branch": format!("codex/{task_id}-{worker}"),
                "mergePolicy": "reviewed_diff_only",
                "resultContract": "typed_evidence_artifact_required",
            })
        })
        .collect::<Vec<_>>();
    json!({
        "schema": WORKTREE_SWARM_SCHEMA,
        "taskId": task_id,
        "baseBranch": base_branch,
        "hierarchyPolicy": "flat_bead_routes_first; swarms_spawn_only_for_execution_or_verification",
        "workers": workers,
        "requiredEvidence": ["git_diff", "files_touched", "tests_or_reason", "risk_summary"],
    })
}

pub fn memory_checkpoint_action(action: &str, subject: &str, note: &str) -> Value {
    json!({
        "schema": MEMORY_CHECKPOINT_SCHEMA,
        "action": action,
        "subject": subject,
        "note": note,
        "allowedActions": ["checkpoint", "rewind", "retain", "recall"],
        "agentchatUtility": "Expose memory controls as user-visible actions instead of hidden context compaction.",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_supported_company_os_uris_to_routes() {
        let resolved = resolve_company_uri("trace://abc").unwrap();
        assert_eq!(resolved.schema, COMPANY_URI_RESOLUTION_SCHEMA);
        assert_eq!(resolved.route, "/workspace/trace?focus=abc");
        assert_eq!(resolved.evidence_ref, "trace://abc");
    }

    #[test]
    fn rejects_unknown_company_uri_scheme() {
        let err = resolve_company_uri("unknown://abc").unwrap_err();
        assert!(err.contains("unsupported Company OS URI scheme"));
    }

    #[test]
    fn worktree_plan_declares_flat_bead_execution_policy() {
        let plan = worktree_swarm_plan("TASK-1", &["fixer".to_string()], "main");
        assert_eq!(
            plan.get("schema").and_then(Value::as_str),
            Some(WORKTREE_SWARM_SCHEMA)
        );
        assert!(
            plan.get("hierarchyPolicy")
                .and_then(Value::as_str)
                .unwrap()
                .contains("flat_bead_routes_first")
        );
    }
}
