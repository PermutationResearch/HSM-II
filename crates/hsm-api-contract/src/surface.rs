//! Transport-neutral declarative Surface documents. These types grant no authority.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use uuid::Uuid;

pub const SURFACE_SCHEMA_V0: &str = "hsm.company_os.surface.v0";
pub const MAX_SURFACE_REQUEST_BYTES: usize = 128 * 1024;
const MAX_NODES: usize = 128;
const MAX_DEPTH: usize = 8;
const MAX_TEXT_BYTES: usize = 16 * 1024;

/// Untrusted publisher input. Host-owned identity, lifecycle, and provenance
/// cannot be supplied in this shape.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SurfaceDraft {
    pub schema: String,
    pub kind: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<Uuid>,
    pub tree: SurfaceNode,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceLifecycle {
    Active,
    Waiting,
    Completed,
    Archived,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceWorkspaceOperation {
    Open,
    Split,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceWorkspaceResourceKind {
    Task,
    Run,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceProvenanceKind {
    Agent,
    Runtime,
    Extension,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SurfaceProvenance {
    pub kind: SurfaceProvenanceKind,
    pub source_id: String,
}

/// Server read projection. Clients must render provenance in trusted chrome.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SurfaceDocument {
    pub id: Uuid,
    pub company_id: Uuid,
    pub owner: String,
    pub revision: i64,
    pub lifecycle: SurfaceLifecycle,
    pub provenance: SurfaceProvenance,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub content: SurfaceDraft,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SurfaceKvEntry {
    pub label: String,
    pub value: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SurfaceInteractionType {
    #[serde(rename = "surface.action")]
    Action,
    #[serde(rename = "surface.change")]
    Change,
    #[serde(rename = "surface.submit")]
    Submit,
}

impl SurfaceInteractionType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Action => "surface.action",
            Self::Change => "surface.change",
            Self::Submit => "surface.submit",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SurfaceInteraction {
    pub event_type: SurfaceInteractionType,
    pub node_key: String,
    #[serde(default)]
    pub input: Option<String>,
}

impl SurfaceInteraction {
    pub fn validate(&self, document: &SurfaceDraft) -> Result<(), String> {
        let mut pending = vec![&document.tree];
        while let Some(node) = pending.pop() {
            match node {
                SurfaceNode::Stack { children, .. }
                | SurfaceNode::Row { children, .. }
                | SurfaceNode::Section { children, .. } => pending.extend(children),
                SurfaceNode::ActionRef { key, .. } if key == &self.node_key => {
                    return if self.event_type == SurfaceInteractionType::Action
                        && self.input.is_none()
                    {
                        Ok(())
                    } else {
                        Err("actionRef only accepts a no-input inspect action".into())
                    };
                }
                SurfaceNode::WorkspaceRequest { key, .. } if key == &self.node_key => {
                    return if self.event_type == SurfaceInteractionType::Action
                        && self.input.is_none()
                    {
                        Ok(())
                    } else {
                        Err("workspaceRequest only accepts a no-input operator action".into())
                    };
                }
                SurfaceNode::Input {
                    key, max_length, ..
                } if key == &self.node_key => {
                    let input = self.input.as_deref().ok_or("input is required")?;
                    if self.event_type == SurfaceInteractionType::Action
                        || input.len() > *max_length
                        || input.contains('\0')
                        || (self.event_type == SurfaceInteractionType::Submit
                            && input.trim().is_empty())
                    {
                        return Err("input does not match the Surface node or its bounds".into());
                    }
                    return Ok(());
                }
                _ => {}
            }
        }
        Err("interaction node was not found or is not interactive".into())
    }
}

/// No executable UI, direct approval control, URL, or command node exists.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum SurfaceNode {
    Stack {
        key: String,
        children: Vec<SurfaceNode>,
    },
    Row {
        key: String,
        children: Vec<SurfaceNode>,
    },
    Section {
        key: String,
        title: String,
        children: Vec<SurfaceNode>,
    },
    Text {
        key: String,
        text: String,
    },
    Markdown {
        key: String,
        text: String,
    },
    Badge {
        key: String,
        label: String,
    },
    Kv {
        key: String,
        entries: Vec<SurfaceKvEntry>,
    },
    Table {
        key: String,
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    Code {
        key: String,
        language: Option<String>,
        text: String,
    },
    Diff {
        key: String,
        text: String,
    },
    ArtifactRef {
        key: String,
        artifact_id: String,
        label: String,
    },
    ResourceRef {
        key: String,
        resource_id: String,
        label: String,
    },
    ActionRef {
        key: String,
        action_id: String,
        label: String,
    },
    /// A bounded human response. Submitting it queues input only for a linked
    /// AgentChat run; the node does not grant tool or approval authority.
    Input {
        key: String,
        label: String,
        max_length: usize,
    },
    /// A linked, host-interpreted workspace request. This node describes
    /// intent only; each client must apply its own local capability check.
    WorkspaceRequest {
        key: String,
        operation: SurfaceWorkspaceOperation,
        resource_kind: SurfaceWorkspaceResourceKind,
        resource_id: Uuid,
        label: String,
    },
}

impl SurfaceDraft {
    pub fn validate(&self) -> Result<(), String> {
        if self.schema != SURFACE_SCHEMA_V0 {
            return Err("unsupported Surface schema".into());
        }
        if !valid_key(&self.kind) {
            return Err("Surface kind must be a bounded identifier".into());
        }
        bounded_text("title", &self.title, 160, false)?;
        let mut keys = HashSet::new();
        let mut pending = vec![(&self.tree, 1_usize)];
        let mut node_count = 0;
        while let Some((node, depth)) = pending.pop() {
            node_count += 1;
            if node_count > MAX_NODES || depth > MAX_DEPTH {
                return Err("Surface tree exceeds node or depth limit".into());
            }
            let key = match node {
                SurfaceNode::Stack { key, .. }
                | SurfaceNode::Row { key, .. }
                | SurfaceNode::Section { key, .. }
                | SurfaceNode::Text { key, .. }
                | SurfaceNode::Markdown { key, .. }
                | SurfaceNode::Badge { key, .. }
                | SurfaceNode::Kv { key, .. }
                | SurfaceNode::Table { key, .. }
                | SurfaceNode::Code { key, .. }
                | SurfaceNode::Diff { key, .. }
                | SurfaceNode::ArtifactRef { key, .. }
                | SurfaceNode::ResourceRef { key, .. }
                | SurfaceNode::ActionRef { key, .. }
                | SurfaceNode::Input { key, .. }
                | SurfaceNode::WorkspaceRequest { key, .. } => key,
            };
            if !valid_key(key) || !keys.insert(key.as_str()) {
                return Err("Surface node keys must be valid and unique".into());
            }
            match node {
                SurfaceNode::Stack { children, .. } | SurfaceNode::Row { children, .. } => {
                    pending.extend(children.iter().map(|child| (child, depth + 1)));
                }
                SurfaceNode::Section {
                    title, children, ..
                } => {
                    bounded_text("section title", title, 160, false)?;
                    pending.extend(children.iter().map(|child| (child, depth + 1)));
                }
                SurfaceNode::Text { text, .. }
                | SurfaceNode::Markdown { text, .. }
                | SurfaceNode::Diff { text, .. } => {
                    bounded_text("content", text, MAX_TEXT_BYTES, true)?;
                }
                SurfaceNode::Badge { label, .. } => {
                    bounded_text("badge label", label, 160, false)?;
                }
                SurfaceNode::Kv { entries, .. } => {
                    if entries.len() > 100 {
                        return Err("too many key-value entries".into());
                    }
                    for entry in entries {
                        bounded_text("key-value label", &entry.label, 160, false)?;
                        bounded_text("key-value value", &entry.value, 512, true)?;
                    }
                }
                SurfaceNode::Table { columns, rows, .. } => {
                    if columns.is_empty() || columns.len() > 12 || rows.len() > 100 {
                        return Err("table dimensions are out of bounds".into());
                    }
                    for column in columns {
                        bounded_text("column", column, 160, false)?;
                    }
                    for row in rows {
                        if row.len() != columns.len() {
                            return Err("table row does not match columns".into());
                        }
                        for cell in row {
                            bounded_text("table cell", cell, 512, true)?;
                        }
                    }
                }
                SurfaceNode::Code { language, text, .. } => {
                    if language.as_ref().is_some_and(|value| !valid_key(value)) {
                        return Err("invalid code language".into());
                    }
                    bounded_text("code", text, MAX_TEXT_BYTES, true)?;
                }
                SurfaceNode::ArtifactRef {
                    artifact_id, label, ..
                }
                | SurfaceNode::ResourceRef {
                    resource_id: artifact_id,
                    label,
                    ..
                }
                | SurfaceNode::ActionRef {
                    action_id: artifact_id,
                    label,
                    ..
                } => {
                    bounded_ref(artifact_id)?;
                    bounded_text("reference label", label, 160, false)?;
                }
                SurfaceNode::Input {
                    label, max_length, ..
                } => {
                    bounded_text("input label", label, 160, false)?;
                    if !(1..=4096).contains(max_length) {
                        return Err("input maxLength must be 1–4096".into());
                    }
                }
                SurfaceNode::WorkspaceRequest {
                    operation,
                    resource_kind,
                    resource_id,
                    label,
                    ..
                } => {
                    bounded_text("workspace request label", label, 160, false)?;
                    let linked_resource = match resource_kind {
                        SurfaceWorkspaceResourceKind::Task => self.task_id,
                        SurfaceWorkspaceResourceKind::Run => self.run_id,
                    };
                    if linked_resource != Some(*resource_id) {
                        return Err(
                            "workspace requests must target the Surface's linked task or run"
                                .into(),
                        );
                    }
                    if *operation == SurfaceWorkspaceOperation::Split
                        && *resource_kind != SurfaceWorkspaceResourceKind::Task
                    {
                        return Err("split workspace requests must target a linked task".into());
                    }
                }
            }
        }
        if serde_json::to_vec(self)
            .map_err(|error| error.to_string())?
            .len()
            > MAX_SURFACE_REQUEST_BYTES
        {
            return Err("Surface document exceeds byte limit".into());
        }
        Ok(())
    }
}

fn valid_key(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn bounded_text(field: &str, value: &str, max: usize, empty_ok: bool) -> Result<(), String> {
    if value.len() > max || (!empty_ok && value.trim().is_empty()) || value.contains('\0') {
        return Err(format!("{field} is empty or exceeds its limit"));
    }
    Ok(())
}

fn bounded_ref(value: &str) -> Result<(), String> {
    if value.is_empty()
        || value.len() > 256
        || value.contains("://")
        || value.chars().any(char::is_control)
    {
        return Err("reference must be a bounded Company OS identity".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn review() -> Value {
        json!({
            "schema": SURFACE_SCHEMA_V0,
            "kind": "run_review",
            "title": "Launch review",
            "tree": {"type": "stack", "key": "root", "children": [
                {"type": "text", "key": "summary", "text": "Two blockers"},
                {"type": "table", "key": "blockers", "columns": ["Blocker", "Owner"], "rows": [["Auth", "Platform"]]},
                {"type": "actionRef", "key": "review", "actionId": "00000000-0000-4000-8000-000000000001", "label": "Review proposal"}
            ]}
        })
    }

    #[test]
    fn run_review_is_a_portable_document() {
        let draft: SurfaceDraft = serde_json::from_value(review()).unwrap();
        draft.validate().unwrap();
        assert_eq!(serde_json::to_value(draft).unwrap(), review());
    }

    #[test]
    fn publishers_cannot_send_authority_or_executable_nodes() {
        let mut company = review();
        company["companyId"] = json!(Uuid::new_v4());
        assert!(serde_json::from_value::<SurfaceDraft>(company).is_err());

        let mut script = review();
        script["tree"]["children"][0]["type"] = json!("script");
        assert!(serde_json::from_value::<SurfaceDraft>(script).is_err());

        let mut approval = review();
        approval["tree"]["children"][0]["type"] = json!("approval");
        assert!(serde_json::from_value::<SurfaceDraft>(approval).is_err());
    }

    #[test]
    fn malformed_or_excessive_documents_are_rejected() {
        let mut duplicate: SurfaceDraft = serde_json::from_value(review()).unwrap();
        if let SurfaceNode::Stack { children, .. } = &mut duplicate.tree {
            if let SurfaceNode::Text { key, .. } = &mut children[0] {
                *key = "root".into();
            }
        }
        assert!(
            duplicate.validate().is_err(),
            "keys must be unique across the tree"
        );

        let mut malformed: SurfaceDraft = serde_json::from_value(review()).unwrap();
        if let SurfaceNode::Stack { children, .. } = &mut malformed.tree {
            if let SurfaceNode::Table { rows, .. } = &mut children[1] {
                rows.push(vec!["one cell".into()]);
            }
        }
        assert!(
            malformed.validate().is_err(),
            "every table row must match its columns"
        );

        let mut excessive: SurfaceDraft = serde_json::from_value(review()).unwrap();
        excessive.title = "x".repeat(MAX_TEXT_BYTES + 1);
        assert!(excessive.validate().is_err(), "text must be bounded");
    }

    #[test]
    fn interaction_requires_a_matching_node_and_bounded_input() {
        let mut draft: SurfaceDraft = serde_json::from_value(review()).unwrap();
        if let SurfaceNode::Stack { children, .. } = &mut draft.tree {
            children.push(SurfaceNode::Input {
                key: "response".into(),
                label: "Response".into(),
                max_length: 12,
            });
        }
        let submit = SurfaceInteraction {
            event_type: SurfaceInteractionType::Submit,
            node_key: "response".into(),
            input: Some("Proceed".into()),
        };
        submit.validate(&draft).unwrap();
        let oversized = SurfaceInteraction {
            input: Some("x".repeat(13)),
            ..submit.clone()
        };
        assert!(oversized.validate(&draft).is_err());
        let wrong_node = SurfaceInteraction {
            node_key: "review".into(),
            ..submit.clone()
        };
        assert!(wrong_node.validate(&draft).is_err());
        let action = SurfaceInteraction {
            event_type: SurfaceInteractionType::Action,
            node_key: "review".into(),
            input: None,
        };
        action.validate(&draft).unwrap();
        assert!(
            SurfaceInteraction {
                input: Some("approve".into()),
                ..action
            }
            .validate(&draft)
            .is_err()
        );
    }

    #[test]
    fn workspace_requests_are_linked_and_emit_only_operator_actions() {
        let draft: SurfaceDraft = serde_json::from_value(json!({
            "schema": SURFACE_SCHEMA_V0,
            "kind": "run_review",
            "title": "Run review",
            "runId": "00000000-0000-4000-8000-000000000001",
            "taskId": "00000000-0000-4000-8000-000000000002",
            "tree": {
                "type": "workspaceRequest",
                "key": "open-task",
                "operation": "open",
                "resourceKind": "task",
                "resourceId": "00000000-0000-4000-8000-000000000002",
                "label": "Open linked task"
            }
        }))
        .unwrap();
        draft.validate().unwrap();
        SurfaceInteraction {
            event_type: SurfaceInteractionType::Action,
            node_key: "open-task".into(),
            input: None,
        }
        .validate(&draft)
        .unwrap();

        let mut unlinked = draft.clone();
        if let SurfaceNode::WorkspaceRequest { resource_id, .. } = &mut unlinked.tree {
            *resource_id = Uuid::new_v4();
        }
        assert!(unlinked.validate().is_err());

        let mut split_run = draft;
        let run_id = split_run.run_id.unwrap();
        if let SurfaceNode::WorkspaceRequest {
            operation,
            resource_kind,
            resource_id,
            ..
        } = &mut split_run.tree
        {
            *operation = SurfaceWorkspaceOperation::Split;
            *resource_kind = SurfaceWorkspaceResourceKind::Run;
            *resource_id = run_id;
        }
        assert!(split_run.validate().is_err());
    }
}
