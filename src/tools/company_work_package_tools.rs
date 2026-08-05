//! Company OS authored-work package tools.

use async_trait::async_trait;
use serde_json::{json, Value};
use std::path::PathBuf;

use crate::company_os::work_packages::{
    context_canvas_branch, daemon_install_plan, daemon_validate_content, daemon_wake_receipt,
    halo_trace_report, json_object, read_daemon_from_path, read_work_package_content,
    workflow_compile_path, workflow_doctor_path, workflow_root_from_param, workflow_trigger_path,
};

use super::{Tool, ToolOutput};

const TOOL_DAEMON_VALIDATE: &str = "company_daemon_validate";
const TOOL_DAEMON_INSTALL: &str = "company_daemon_install";
const TOOL_DAEMON_WAKE: &str = "company_daemon_wake";
const TOOL_WORKFLOW_COMPILE: &str = "company_workflow_compile";
const TOOL_WORKFLOW_DOCTOR: &str = "company_workflow_doctor";
const TOOL_WORKFLOW_TRIGGER: &str = "company_workflow_trigger";
const TOOL_HALO_TRACE_REPORT: &str = "company_halo_trace_report";
const TOOL_CONTEXT_CANVAS_BRANCH: &str = "company_context_canvas_branch";

fn string_param<'a>(params: &'a Value, key: &str) -> Option<&'a str> {
    params
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn bool_param(params: &Value, key: &str, default: bool) -> bool {
    params.get(key).and_then(Value::as_bool).unwrap_or(default)
}

fn content_or_daemon_path(params: &Value) -> Result<(String, String), String> {
    if let Some(content) = string_param(params, "content") {
        let source = string_param(params, "source")
            .unwrap_or("inline")
            .to_string();
        return Ok((content.to_string(), source));
    }
    read_daemon_from_path(string_param(params, "path"))
}

fn read_json_path(path: &str) -> Result<Value, String> {
    let p = PathBuf::from(path);
    if p.is_absolute() {
        return Err("absolute trace paths are not allowed".to_string());
    }
    if p.components()
        .any(|part| matches!(part, std::path::Component::ParentDir))
    {
        return Err("trace paths containing `..` are not allowed".to_string());
    }
    let root = std::env::current_dir()
        .map_err(|e| format!("current_dir failed: {e}"))?
        .canonicalize()
        .map_err(|e| format!("workspace canonicalization failed: {e}"))?;
    let full = root.join(p);
    let resolved = full
        .canonicalize()
        .map_err(|e| format!("{}: {e}", full.to_string_lossy()))?;
    if !resolved.starts_with(&root) {
        return Err("resolved trace path escapes the workspace root".to_string());
    }
    let raw = read_work_package_content(&resolved, 4 * 1024 * 1024)?;
    serde_json::from_str(&raw).map_err(|e| format!("{}: {e}", resolved.to_string_lossy()))
}

fn tool_json(value: Value) -> ToolOutput {
    ToolOutput::success(serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string()))
        .with_metadata(value)
}

fn daemon_schema(extra: Value) -> Value {
    let mut props = json_object(&json!({
        "path": {
            "type": "string",
            "description": "Path to .agents/daemons/<daemon_id>/DAEMON.md. Defaults to the repo sample daemon."
        },
        "content": {
            "type": "string",
            "description": "Inline DAEMON.md content. Overrides path."
        },
        "source": {
            "type": "string",
            "description": "Source label when using inline content."
        }
    }));
    if let Some(extra_props) = extra.as_object() {
        for (k, v) in extra_props {
            props.insert(k.clone(), v.clone());
        }
    }
    json!({ "type": "object", "properties": props })
}

pub struct CompanyDaemonValidateTool;
pub struct CompanyDaemonInstallTool;
pub struct CompanyDaemonWakeTool;
pub struct CompanyWorkflowCompileTool;
pub struct CompanyWorkflowDoctorTool;
pub struct CompanyWorkflowTriggerTool;
pub struct CompanyHaloTraceReportTool;
pub struct CompanyContextCanvasBranchTool;

impl Default for CompanyDaemonValidateTool {
    fn default() -> Self {
        Self::new()
    }
}

impl CompanyDaemonValidateTool {
    pub fn new() -> Self {
        Self
    }
}

impl Default for CompanyDaemonInstallTool {
    fn default() -> Self {
        Self::new()
    }
}

impl CompanyDaemonInstallTool {
    pub fn new() -> Self {
        Self
    }
}

impl Default for CompanyDaemonWakeTool {
    fn default() -> Self {
        Self::new()
    }
}

impl CompanyDaemonWakeTool {
    pub fn new() -> Self {
        Self
    }
}

impl Default for CompanyWorkflowCompileTool {
    fn default() -> Self {
        Self::new()
    }
}

impl CompanyWorkflowCompileTool {
    pub fn new() -> Self {
        Self
    }
}

impl Default for CompanyWorkflowDoctorTool {
    fn default() -> Self {
        Self::new()
    }
}

impl CompanyWorkflowDoctorTool {
    pub fn new() -> Self {
        Self
    }
}

impl Default for CompanyWorkflowTriggerTool {
    fn default() -> Self {
        Self::new()
    }
}

impl CompanyWorkflowTriggerTool {
    pub fn new() -> Self {
        Self
    }
}

impl Default for CompanyHaloTraceReportTool {
    fn default() -> Self {
        Self::new()
    }
}

impl CompanyHaloTraceReportTool {
    pub fn new() -> Self {
        Self
    }
}

impl Default for CompanyContextCanvasBranchTool {
    fn default() -> Self {
        Self::new()
    }
}

impl CompanyContextCanvasBranchTool {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl Tool for CompanyDaemonValidateTool {
    fn name(&self) -> &str {
        TOOL_DAEMON_VALIDATE
    }

    fn description(&self) -> &str {
        "Validate a Company OS DaemonPack DAEMON.md file. Checks id, purpose, watch/schedule, routines, deny rules, limits, and install readiness."
    }

    fn parameters_schema(&self) -> Value {
        daemon_schema(json!({}))
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        match content_or_daemon_path(&params) {
            Ok((content, source)) => tool_json(daemon_validate_content(&content, &source)),
            Err(e) => ToolOutput::error(e),
        }
    }
}

#[async_trait]
impl Tool for CompanyDaemonInstallTool {
    fn name(&self) -> &str {
        TOOL_DAEMON_INSTALL
    }

    fn description(&self) -> &str {
        "Create a Company OS DaemonPack install plan: routines, trigger subscriptions, wake policy, and install receipt. This is plan-only unless a scheduler/API persists the returned rows."
    }

    fn parameters_schema(&self) -> Value {
        daemon_schema(json!({
            "company_id": {
                "type": "string",
                "description": "Optional Company OS company id for stable receipt/coalesce ids."
            }
        }))
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        match content_or_daemon_path(&params) {
            Ok((content, source)) => tool_json(daemon_install_plan(
                &content,
                &source,
                string_param(&params, "company_id"),
            )),
            Err(e) => ToolOutput::error(e),
        }
    }
}

#[async_trait]
impl Tool for CompanyDaemonWakeTool {
    fn name(&self) -> &str {
        TOOL_DAEMON_WAKE
    }

    fn description(&self) -> &str {
        "Create a daemon wake receipt and Beads-shaped task payload for a DAEMON.md contract before external action."
    }

    fn parameters_schema(&self) -> Value {
        daemon_schema(json!({
            "company_id": { "type": "string", "description": "Optional company id." },
            "event": { "type": "object", "description": "Observed wake event payload." },
            "create_bead": { "type": "boolean", "description": "Whether to include a Beads-shaped payload.", "default": true }
        }))
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        match content_or_daemon_path(&params) {
            Ok((content, source)) => {
                let event = params.get("event").cloned().unwrap_or_else(|| json!({}));
                tool_json(daemon_wake_receipt(
                    &content,
                    &source,
                    string_param(&params, "company_id"),
                    event,
                    bool_param(&params, "create_bead", true),
                ))
            }
            Err(e) => ToolOutput::error(e),
        }
    }
}

#[async_trait]
impl Tool for CompanyWorkflowCompileTool {
    fn name(&self) -> &str {
        TOOL_WORKFLOW_COMPILE
    }

    fn description(&self) -> &str {
        "Compile company-workflows/registry.yml plus workflows/*.md into a validated Beads DAG artifact."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "root": {
                    "type": "string",
                    "description": "Workflow project root. Defaults to company-workflows."
                }
            }
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        match workflow_root_from_param(string_param(&params, "root")) {
            Ok(root) => tool_json(workflow_compile_path(&root)),
            Err(e) => ToolOutput::error(e),
        }
    }
}

#[async_trait]
impl Tool for CompanyWorkflowDoctorTool {
    fn name(&self) -> &str {
        TOOL_WORKFLOW_DOCTOR
    }

    fn description(&self) -> &str {
        "Run the Company OS workflow doctor over company-workflows: compile status, errors, warnings, and next steps."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "root": {
                    "type": "string",
                    "description": "Workflow project root. Defaults to company-workflows."
                }
            }
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        match workflow_root_from_param(string_param(&params, "root")) {
            Ok(root) => tool_json(workflow_doctor_path(&root)),
            Err(e) => ToolOutput::error(e),
        }
    }
}

#[async_trait]
impl Tool for CompanyWorkflowTriggerTool {
    fn name(&self) -> &str {
        TOOL_WORKFLOW_TRIGGER
    }

    fn description(&self) -> &str {
        "Trigger a compiled Company OS workflow event and return matched workflow steps, Beads-shaped tasks, and a receipt. It does not execute agent steps."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "root": { "type": "string", "description": "Workflow project root. Defaults to company-workflows." },
                "event": { "type": "string", "description": "Event name, e.g. CustomerTicket, Github.PullRequestOpened, cron." },
                "payload": { "type": "object", "description": "Event payload." }
            },
            "required": ["event"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let Some(event) = string_param(&params, "event") else {
            return ToolOutput::error("missing required `event`");
        };
        match workflow_root_from_param(string_param(&params, "root")) {
            Ok(root) => tool_json(workflow_trigger_path(
                &root,
                event,
                params.get("payload").cloned().unwrap_or_else(|| json!({})),
            )),
            Err(e) => ToolOutput::error(e),
        }
    }
}

#[async_trait]
impl Tool for CompanyHaloTraceReportTool {
    fn name(&self) -> &str {
        TOOL_HALO_TRACE_REPORT
    }

    fn description(&self) -> &str {
        "Create a HALO-style trace improvement report from Company OS run events/traces: failures, redundant tool calls, prompt deltas, skill candidates, and eval cases."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "trace": { "type": "object", "description": "Trace/run-events JSON object." },
                "trace_path": { "type": "string", "description": "Path to a JSON trace file when trace is not inline." },
                "goal": { "type": "string", "description": "Optional improvement goal." }
            }
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let trace = if let Some(trace) = params.get("trace").cloned() {
            trace
        } else if let Some(path) = string_param(&params, "trace_path") {
            match read_json_path(path) {
                Ok(v) => v,
                Err(e) => return ToolOutput::error(e),
            }
        } else {
            json!({})
        };
        tool_json(halo_trace_report(trace, string_param(&params, "goal")))
    }
}

#[async_trait]
impl Tool for CompanyContextCanvasBranchTool {
    fn name(&self) -> &str {
        TOOL_CONTEXT_CANVAS_BRANCH
    }

    fn description(&self) -> &str {
        "Create a Rabbithole-style context canvas branch from selected document/task/bead/proof text, with lens prompt, memory artifact, optional Bead, and receipt."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "source_kind": { "type": "string", "enum": ["document", "task", "bead", "proof", "receipt", "memory"], "description": "Source kind." },
                "source_id": { "type": "string", "description": "Source id or path." },
                "selection": { "type": "string", "description": "Selected text." },
                "question": { "type": "string", "description": "Question to branch from the selection." },
                "lens": { "type": "string", "enum": ["explain", "eli5", "risk", "evidence", "next_action", "go_deeper"], "description": "Branch lens." },
                "create_bead": { "type": "boolean", "description": "Whether to include a Bead-shaped task payload.", "default": false }
            },
            "required": ["source_kind", "source_id", "selection", "question"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let Some(source_kind) = string_param(&params, "source_kind") else {
            return ToolOutput::error("missing required `source_kind`");
        };
        let Some(source_id) = string_param(&params, "source_id") else {
            return ToolOutput::error("missing required `source_id`");
        };
        let Some(selection) = string_param(&params, "selection") else {
            return ToolOutput::error("missing required `selection`");
        };
        let Some(question) = string_param(&params, "question") else {
            return ToolOutput::error("missing required `question`");
        };
        tool_json(context_canvas_branch(
            source_kind,
            source_id,
            selection,
            question,
            string_param(&params, "lens").unwrap_or("explain"),
            bool_param(&params, "create_bead", false),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halo_trace_path_rejects_absolute_host_file() {
        let outside =
            std::env::temp_dir().join(format!("hsm-halo-outside-{}.json", std::process::id()));
        std::fs::write(&outside, r#"{"secret":"host-only"}"#).expect("write outside fixture");

        let result = read_json_path(outside.to_str().expect("utf8 temp path"));
        let _ = std::fs::remove_file(&outside);

        assert!(
            result.is_err(),
            "HALO trace_path must stay inside the workspace"
        );
    }
}
