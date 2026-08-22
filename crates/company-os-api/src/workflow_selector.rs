//! Harness-neutral workflow-node selection contracts.
//!
//! A workflow definition describes intent (`NodeExecutionPolicy`); it does
//! not name a vendor process or create an executor.  This module is the
//! small, typed boundary between that intent and the adapters registered by
//! the canonical Company OS runtime.  Resolution is pure and deterministic:
//! callers provide the currently available adapter descriptors, and the
//! result is suitable for recording in a workflow frame's
//! `executor_evidence`.

use company_os_core::workflow_definition::{NodeExecutionPolicy, WorkflowNodeKind};
use serde::{Deserialize, Serialize};

pub const WORKFLOW_SELECTOR_SCHEMA: &str = "hsm.company_os.workflow_node_selector.v1";
pub const WORKFLOW_SELECTOR_VERSION: u16 = 1;

/// A server-authored selector request.  The policy is copied from the
/// validated workflow IR; callers must not construct a different policy from
/// model text at dispatch time.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkflowNodeSelectorRequest {
    pub node_id: String,
    pub node_kind: WorkflowNodeKind,
    pub execution_policy: NodeExecutionPolicy,
}

/// One currently registered adapter capability.  `adapter_id` is an opaque
/// runtime registry identity; `adapter_class` is the portable class exposed to
/// workflow authors.  Neither field is a provider credential or an execution
/// command.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkflowAdapterDescriptor {
    pub adapter_id: String,
    pub adapter_class: String,
    /// Optional logical aliases (for example `coding` or `review`) used by
    /// authored policies.  They remain abstract requirements, not vendor
    /// names.
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub profiles: Vec<String>,
    #[serde(default)]
    pub available: bool,
    #[serde(default)]
    pub priority: u16,
}

impl WorkflowAdapterDescriptor {
    pub fn new(
        adapter_id: impl Into<String>,
        adapter_class: impl Into<String>,
        profiles: impl IntoIterator<Item = impl Into<String>>,
        priority: u16,
    ) -> Self {
        Self {
            adapter_id: adapter_id.into(),
            adapter_class: adapter_class.into(),
            aliases: Vec::new(),
            profiles: profiles.into_iter().map(Into::into).collect(),
            available: true,
            priority,
        }
    }
}

/// The auditable result stored with the frame.  `selected_adapter` is the
/// opaque registry identity, while `selected_adapter_class` and
/// `selected_profile` are stable, provider-neutral product vocabulary.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkflowNodeSelectorResolution {
    pub schema: &'static str,
    pub version: u16,
    pub node_id: String,
    pub node_kind: WorkflowNodeKind,
    pub requested_profile: String,
    pub selected_adapter: String,
    pub selected_adapter_class: String,
    pub selected_profile: String,
    pub fallback_applied: bool,
    pub rationale: String,
}

impl WorkflowNodeSelectorResolution {
    /// Wrap the resolution in the existing frame evidence namespace.  The
    /// frame ledger remains the authority; this is only an evidence payload.
    pub fn executor_evidence(&self) -> serde_json::Value {
        serde_json::json!({
            "workflow_node_selector": self,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WorkflowNodeSelectorError {
    EmptyNodeId,
    DuplicateAdapterId(String),
    EmptyAdapterIdentity,
    UnsupportedProfile {
        profile: String,
    },
    UnsupportedAdapterClass {
        classes: Vec<String>,
    },
    AmbiguousSelection {
        profile: String,
        adapter_ids: Vec<String>,
    },
}

impl std::fmt::Display for WorkflowNodeSelectorError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyNodeId => formatter.write_str("workflow selector requires a node id"),
            Self::DuplicateAdapterId(adapter_id) => {
                write!(
                    formatter,
                    "workflow selector adapter id {adapter_id:?} is duplicated"
                )
            }
            Self::EmptyAdapterIdentity => {
                formatter.write_str("workflow selector adapter identity must be non-empty")
            }
            Self::UnsupportedProfile { profile } => {
                write!(
                    formatter,
                    "workflow selector profile {profile:?} is unsupported"
                )
            }
            Self::UnsupportedAdapterClass { classes } => write!(
                formatter,
                "workflow selector adapter classes are unavailable: {}",
                classes.join(", ")
            ),
            Self::AmbiguousSelection {
                profile,
                adapter_ids,
            } => write!(
                formatter,
                "workflow selector profile {profile:?} is ambiguous across adapters: {}",
                adapter_ids.join(", ")
            ),
        }
    }
}

impl std::error::Error for WorkflowNodeSelectorError {}

/// Resolve one node against a caller-owned snapshot of the registered
/// adapters.  Exact profiles and adapter classes are honoured; `auto` is a
/// valid profile only when an adapter explicitly advertises it.  A priority
/// can break a deliberate registry ordering, but equal-priority candidates
/// fail closed instead of silently selecting a provider.
pub fn resolve_workflow_node(
    request: &WorkflowNodeSelectorRequest,
    adapters: &[WorkflowAdapterDescriptor],
) -> Result<WorkflowNodeSelectorResolution, WorkflowNodeSelectorError> {
    if request.node_id.trim().is_empty() {
        return Err(WorkflowNodeSelectorError::EmptyNodeId);
    }

    let mut seen_ids = std::collections::BTreeSet::new();
    for adapter in adapters {
        if adapter.adapter_id.trim().is_empty() || adapter.adapter_class.trim().is_empty() {
            return Err(WorkflowNodeSelectorError::EmptyAdapterIdentity);
        }
        if !seen_ids.insert(normalize_identity(&adapter.adapter_id)) {
            return Err(WorkflowNodeSelectorError::DuplicateAdapterId(
                adapter.adapter_id.clone(),
            ));
        }
    }

    let policy = &request.execution_policy;
    let requested_profile = normalize_profile(policy.profile().unwrap_or("auto"));
    let classes = policy
        .adapter_classes()
        .iter()
        .map(|class| normalize_identity(class))
        .collect::<Vec<_>>();

    let (selected, selected_profile, fallback_applied) =
        match select_candidate(&requested_profile, &classes, adapters)? {
            Some(candidate) => (candidate, requested_profile.clone(), false),
            None => {
                let Some(fallback) = policy.fallback().map(normalize_profile) else {
                    if classes.is_empty() || has_available_class(&classes, adapters) {
                        return Err(WorkflowNodeSelectorError::UnsupportedProfile {
                            profile: requested_profile,
                        });
                    }
                    return Err(WorkflowNodeSelectorError::UnsupportedAdapterClass { classes });
                };
                let Some(candidate) = select_candidate(&fallback, &classes, adapters)? else {
                    return Err(
                        if classes.is_empty() || has_available_class(&classes, adapters) {
                            WorkflowNodeSelectorError::UnsupportedProfile { profile: fallback }
                        } else {
                            WorkflowNodeSelectorError::UnsupportedAdapterClass { classes }
                        },
                    );
                };
                (candidate, fallback, true)
            }
        };

    let rationale = if fallback_applied {
        format!(
            "requested profile {requested_profile:?} was unavailable; explicit fallback {selected_profile:?} resolved to adapter class {:?}",
            selected.adapter_class
        )
    } else {
        format!(
            "requested profile {requested_profile:?} resolved to adapter class {:?} from the registered adapter snapshot",
            selected.adapter_class
        )
    };

    Ok(WorkflowNodeSelectorResolution {
        schema: WORKFLOW_SELECTOR_SCHEMA,
        version: WORKFLOW_SELECTOR_VERSION,
        node_id: request.node_id.clone(),
        node_kind: request.node_kind,
        requested_profile,
        selected_adapter: selected.adapter_id.clone(),
        selected_adapter_class: selected.adapter_class.clone(),
        selected_profile,
        fallback_applied,
        rationale,
    })
}

fn select_candidate<'a>(
    profile: &str,
    classes: &[String],
    adapters: &'a [WorkflowAdapterDescriptor],
) -> Result<Option<&'a WorkflowAdapterDescriptor>, WorkflowNodeSelectorError> {
    let candidates = adapters
        .iter()
        .filter(|adapter| adapter.available)
        .filter(|adapter| {
            classes.is_empty()
                || classes.iter().any(|class| {
                    class == &normalize_identity(&adapter.adapter_class)
                        || adapter
                            .aliases
                            .iter()
                            .any(|alias| class == &normalize_identity(alias))
                })
        })
        .filter(|adapter| {
            adapter
                .profiles
                .iter()
                .any(|candidate| normalize_profile(candidate) == profile)
        })
        .collect::<Vec<_>>();
    if candidates.is_empty() {
        return Ok(None);
    }

    let minimum_priority = candidates
        .iter()
        .map(|candidate| candidate.priority)
        .min()
        .expect("non-empty candidates have a priority");
    let best = candidates
        .into_iter()
        .filter(|candidate| candidate.priority == minimum_priority)
        .collect::<Vec<_>>();
    if best.len() != 1 {
        return Err(WorkflowNodeSelectorError::AmbiguousSelection {
            profile: profile.to_owned(),
            adapter_ids: best
                .into_iter()
                .map(|candidate| candidate.adapter_id.clone())
                .collect(),
        });
    }
    Ok(best.into_iter().next())
}

fn has_available_class(classes: &[String], adapters: &[WorkflowAdapterDescriptor]) -> bool {
    !classes.is_empty()
        && adapters.iter().any(|adapter| {
            adapter.available
                && classes.iter().any(|class| {
                    class == &normalize_identity(&adapter.adapter_class)
                        || adapter
                            .aliases
                            .iter()
                            .any(|alias| class == &normalize_identity(alias))
                })
        })
}

fn normalize_identity(value: &str) -> String {
    value.trim().to_ascii_lowercase()
}

fn normalize_profile(value: &str) -> String {
    normalize_identity(value).replace('-', "_")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(
        profile: Option<&str>,
        classes: &[&str],
        fallback: Option<&str>,
    ) -> WorkflowNodeSelectorRequest {
        let source = format!(
            "---\nname: selector\nversion: 1\n---\n\n```hsm-workflow\n<Task id=\"node\"{}{}{} />\n```",
            profile.map_or(String::new(), |value| format!(" profile=\"{value}\"")),
            if classes.is_empty() {
                String::new()
            } else {
                format!(" adapterClasses=\"{}\"", classes.join(","))
            },
            fallback.map_or(String::new(), |value| format!(" fallback=\"{value}\"")),
        );
        let definition = company_os_core::workflow_definition::compile_workflow_markdown(&source)
            .expect("selector fixture compiles")
            .definition()
            .clone();
        let node = match definition.root() {
            company_os_core::workflow_definition::WorkflowNode::Task(node) => node,
            other => panic!("unexpected selector fixture node: {other:?}"),
        };
        WorkflowNodeSelectorRequest {
            node_id: node.id().to_owned(),
            node_kind: WorkflowNodeKind::Task,
            execution_policy: node.execution_policy().clone(),
        }
    }

    fn adapters() -> Vec<WorkflowAdapterDescriptor> {
        vec![
            WorkflowAdapterDescriptor::new(
                "native",
                "native",
                ["auto", "standard", "reviewer"],
                10,
            ),
            WorkflowAdapterDescriptor::new("rlm", "rlm", ["auto", "deep_code"], 20),
        ]
    }

    #[test]
    fn explicit_profile_and_class_resolve_to_a_portable_adapter_record() {
        let result =
            resolve_workflow_node(&request(Some("deep-code"), &["rlm"], None), &adapters())
                .expect("explicit selector resolves");
        assert_eq!(result.selected_adapter, "rlm");
        assert_eq!(result.selected_adapter_class, "rlm");
        assert_eq!(result.selected_profile, "deep_code");
        assert!(!result.fallback_applied);
        assert_eq!(result.schema, WORKFLOW_SELECTOR_SCHEMA);
        assert_eq!(
            result.executor_evidence()["workflow_node_selector"]["nodeId"],
            "node"
        );
    }

    #[test]
    fn unavailable_profile_uses_only_the_declared_fallback() {
        let result = resolve_workflow_node(
            &request(Some("harness"), &[], Some("standard")),
            &adapters(),
        )
        .expect("declared fallback resolves");
        assert_eq!(result.selected_adapter, "native");
        assert_eq!(result.selected_profile, "standard");
        assert!(result.fallback_applied);
        assert!(result.rationale.contains("fallback"));
    }

    #[test]
    fn equal_priority_candidates_fail_closed_as_ambiguous() {
        let mut available = adapters();
        available.push(WorkflowAdapterDescriptor::new(
            "other",
            "native",
            ["standard"],
            10,
        ));
        let error =
            resolve_workflow_node(&request(Some("standard"), &["native"], None), &available)
                .expect_err("ambiguous selection must refuse");
        assert!(matches!(
            error,
            WorkflowNodeSelectorError::AmbiguousSelection { .. }
        ));
    }

    #[test]
    fn unsupported_class_and_duplicate_registry_identity_fail_closed() {
        let error =
            resolve_workflow_node(&request(Some("harness"), &["native"], None), &adapters())
                .expect_err("unsupported profile must refuse");
        assert!(matches!(
            error,
            WorkflowNodeSelectorError::UnsupportedProfile { .. }
        ));

        let error = resolve_workflow_node(
            &request(Some("standard"), &["future_harness"], None),
            &adapters(),
        )
        .expect_err("unknown class must refuse");
        assert!(matches!(
            error,
            WorkflowNodeSelectorError::UnsupportedAdapterClass { .. }
        ));

        let mut duplicate = adapters();
        duplicate.push(WorkflowAdapterDescriptor::new(
            "native",
            "other",
            ["standard"],
            20,
        ));
        let error = resolve_workflow_node(&request(Some("standard"), &[], None), &duplicate)
            .expect_err("duplicate adapter id must refuse");
        assert!(matches!(
            error,
            WorkflowNodeSelectorError::DuplicateAdapterId(_)
        ));
    }
}
