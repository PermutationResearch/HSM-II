//! The ordinary signed task MCP floor is an exact operation contract.
//! It does not grant general tool dispatch or replace live principal admission.

use axum::http::Method;
use uuid::Uuid;

use crate::company_os::work_package_governance::{SCOPE_TASKS, SCOPE_TOOLS};

fn uuid(segment: &str) -> bool {
    Uuid::parse_str(segment).is_ok()
}

/// Known task tools cannot use another route even with a broader signed scope.
/// Other tools retain the existing tools transport requirement.
pub(super) fn required_scope(method: &Method, path: &str, tool: &str) -> Option<&'static str> {
    if tool == "company_os_health" {
        return (*method == Method::GET && path == "/api/company/health").then_some(SCOPE_TASKS);
    }
    let parts: Vec<_> = path.split('/').collect();
    let company_route = matches!(parts.as_slice(), ["", "api", "company", "companies", company, ..] if uuid(company));
    let tail = if company_route { &parts[5..] } else { &[] };
    let matches = match tool {
        "company_os_get_company" => *method == Method::GET && company_route && tail.is_empty(),
        "company_os_dashboard" => *method == Method::GET && tail == ["dashboard"],
        "company_os_list_tasks" => *method == Method::GET && tail == ["tasks"],
        "company_os_list_task_events" => {
            *method == Method::GET && matches!(tail, ["tasks", task, "events"] if uuid(task))
        }
        "company_os_list_agent_runs" => *method == Method::GET && tail == ["agent-runs"],
        "company_os_run_story" => {
            *method == Method::GET && matches!(tail, ["agent-runs", run, "story"] if uuid(run))
        }
        "company_os_workflow_frame_timeline" => {
            *method == Method::GET
                && matches!(tail, ["agent-runs", run, "workflow-frames", "timeline"] if uuid(run))
        }
        "company_os_list_papercuts" => *method == Method::GET && tail == ["papercuts"],
        "company_os_list_papercut_occurrences" => {
            *method == Method::GET
                && matches!(tail, ["papercuts", papercut, "occurrences"] if uuid(papercut))
        }
        "company_os_papercut" => *method == Method::POST && tail == ["papercuts"],
        "company_os_describe_tool" => {
            *method == Method::GET && matches!(tail, ["tools", key, "describe"] if !key.is_empty())
        }
        "company_os_delegate_subagent" => {
            *method == Method::POST
                && (matches!(tail, ["runs", run, "subagents"] if uuid(run))
                    || matches!(tail, ["subagent-spawns", spawn, "execute"] if uuid(spawn)))
        }
        // Discovery persists evidence under SCOPE_TOOLS; it is not a task-floor read.
        _ => return Some(SCOPE_TOOLS),
    };
    matches.then_some(SCOPE_TASKS)
}
