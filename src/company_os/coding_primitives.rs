use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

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
    if resource_id.contains('/')
        || resource_id.contains('\\')
        || matches!(resource_id, "." | "..")
    {
        return Err("Company OS URI resource id must be a single safe path segment".to_string());
    }
    // Percent-encode before interpolating into a route: an unencoded id can
    // carry `/`/`..` (path traversal into a path segment, e.g. `run://../../settings`)
    // or `&`/`#` (query-parameter injection, e.g. `evidence://x&tab=other`).
    // `.`/`-`/`_`/`~`/alphanumerics survive unencoded (RFC 3986 unreserved set),
    // so ordinary ids render unchanged.
    let safe_id = urlencoding::encode(resource_id);
    // Only routes the console actually reads the identifying param/segment from
    // are marked accepted; the rest land on a generic page that ignores it.
    let (route, label, consumed_by_console) = match scheme {
        "task" | "bead" => (
            format!("/workspace/issues?focus={safe_id}"),
            format!("Task / bead {resource_id}"),
            true,
        ),
        "run" => (
            format!("/workspace/runs/{safe_id}"),
            format!("Run {resource_id}"),
            true,
        ),
        "trace" => (
            format!("/workspace/trace?focus={safe_id}"),
            format!("Trace {resource_id}"),
            false,
        ),
        "evidence" => (
            format!("/workspace/files?focus={safe_id}&tab=evidence"),
            format!("Evidence {resource_id}"),
            false,
        ),
        "skill" => (
            format!("/workspace/playbooks?skill={safe_id}"),
            format!("Skill {resource_id}"),
            false,
        ),
        "customer" => (
            format!("/workspace/agents?customer={safe_id}"),
            format!("Customer {resource_id}"),
            false,
        ),
        "conflict" => (
            format!("/workspace/review?conflict={safe_id}"),
            format!("Conflict {resource_id}"),
            false,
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
        accepted_by_agentchat: consumed_by_console,
    })
}

pub fn lsp_bridge_request(
    workspace: &str,
    language: &str,
    action: &str,
    file: Option<&str>,
) -> Value {
    let action_supported = matches!(action, "start" | "status" | "stop");
    json!({
        "schema": LSP_BRIDGE_SCHEMA,
        "workspace": workspace,
        "language": language,
        "action": action,
        "file": file,
        "actionStatus": if action_supported { "available" } else { "unavailable" },
        // Only start/status/stop drive a real managed language-server process
        // (see LspBridgeRequestTool::execute); diagnostics/hover/references/
        // definition/rename_preview/code_action have no JSON-RPC implementation
        // and must not be advertised as supported until one exists.
        "supportedActions": ["start", "status", "stop"],
        "plannedActions": ["diagnostics", "hover", "references", "definition", "rename_preview", "code_action"],
        "evidenceKinds": ["diagnostics", "symbol_resolution", "safe_edit_preconditions"],
        "agentchatUtility": "Use start/status/stop to manage a language-server process. Diagnostics/hover/references citation is not implemented yet; do not claim it happened.",
    })
}

pub fn dap_bridge_request(workspace: &str, adapter: &str, action: &str) -> Value {
    let action_supported = matches!(action, "start" | "status" | "stop");
    json!({
        "schema": DAP_BRIDGE_SCHEMA,
        "workspace": workspace,
        "adapter": adapter,
        "action": action,
        "actionStatus": if action_supported { "available" } else { "unavailable" },
        // Only start/status/stop drive a real managed debug-adapter process
        // (see DapBridgeRequestTool::execute); launch/attach/set_breakpoint/
        // stack_trace/scopes/variables/continue/step_over/evaluate have no
        // debug-adapter-protocol implementation and must not be advertised as
        // supported until one exists.
        "supportedActions": ["start", "status", "stop"],
        "plannedActions": ["launch", "attach", "set_breakpoint", "stack_trace", "scopes", "variables", "continue", "step_over", "evaluate"],
        "evidenceKinds": ["breakpoint", "stack", "variables", "runtime_probe"],
        "agentchatUtility": "Use start/status/stop to manage a debug-adapter process. Breakpoint/stack/variable inspection is not implemented yet; do not claim self-healing was verified this way.",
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

const MEMORY_CHECKPOINT_ALLOWED_ACTIONS: [&str; 4] = ["checkpoint", "rewind", "retain", "recall"];

/// Builds a memory-checkpoint action descriptor.
///
/// No checkpoint/rewind/retain/recall backend is wired up anywhere in this
/// crate: this only echoes and validates the requested inputs into a typed
/// descriptor. `recognizedAction` and `executed` are explicit so a caller
/// cannot mistake the descriptor for proof the action ran.
pub fn memory_checkpoint_action(action: &str, subject: &str, note: &str) -> Value {
    let recognized_action = MEMORY_CHECKPOINT_ALLOWED_ACTIONS.contains(&action);
    json!({
        "schema": MEMORY_CHECKPOINT_SCHEMA,
        "action": action,
        "subject": subject,
        "note": note,
        "allowedActions": MEMORY_CHECKPOINT_ALLOWED_ACTIONS,
        "recognizedAction": recognized_action,
        "status": "unavailable",
        "executed": false,
        "agentchatUtility": "Describes a requested memory action as a user-visible surface for the operator; it does not itself checkpoint, rewind, retain, or recall anything.",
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
        assert!(plan
            .get("hierarchyPolicy")
            .and_then(Value::as_str)
            .unwrap()
            .contains("flat_bead_routes_first"));
    }
}
