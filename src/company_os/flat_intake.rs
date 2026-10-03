use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub const TASK_ENVELOPE_SCHEMA: &str = "company_os.task_envelope.v1";
pub const EQUIVALENCE_REPORT_SCHEMA: &str = "company_os.envelope_equivalence_report.v1";
pub const BEAD_ROUTING_SCHEMA: &str = "company_os.flat_bead_routing_decision.v1";

const ALLOWED_SOURCES: &[&str] = &["email", "dm", "ticket", "browser", "file", "api", "manual"];
const TYPED_EDGES: &[&str] = &[
    "blocks",
    "duplicates",
    "depends_on",
    "evidence_for",
    "follow_up_of",
];
const SAVED_VIEWS: &[&str] = &[
    "Customer evidence",
    "Ready work",
    "Needs human",
    "TRL proof",
];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskEnvelopeInput {
    pub source: Option<String>,
    pub source_ref: Option<String>,
    pub intent: Option<String>,
    pub priority: Option<i32>,
    pub project_hint: Option<String>,
    pub customer_hint: Option<String>,
    pub evidence_refs: Vec<String>,
    pub dedupe_keys: Vec<String>,
    pub tags: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskEnvelope {
    pub schema: &'static str,
    pub source: String,
    #[serde(rename = "sourceRef")]
    pub source_ref: String,
    pub intent: String,
    pub priority: String,
    #[serde(rename = "projectHint")]
    pub project_hint: Option<String>,
    #[serde(rename = "customerHint")]
    pub customer_hint: Option<String>,
    #[serde(rename = "evidenceRefs")]
    pub evidence_refs: Vec<String>,
    #[serde(rename = "dedupeKeys")]
    pub dedupe_keys: Vec<String>,
    pub tags: Vec<String>,
}

fn clean(value: Option<String>) -> Option<String> {
    value
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn clean_vec(values: Vec<String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    values
        .into_iter()
        .filter_map(|v| clean(Some(v)))
        .filter(|v| seen.insert(v.clone()))
        .collect()
}

fn slug(value: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in value.chars().flat_map(char::to_lowercase) {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
        if out.len() >= 80 {
            break;
        }
    }
    out.trim_matches('-').to_string()
}

fn normalize_source(source: Option<String>) -> String {
    let source = clean(source)
        .unwrap_or_else(|| "manual".to_string())
        .to_ascii_lowercase();
    if ALLOWED_SOURCES.contains(&source.as_str()) {
        source
    } else {
        "manual".to_string()
    }
}

fn normalize_priority(priority: Option<i32>) -> String {
    match priority.unwrap_or(0) {
        p if p >= 80 => "urgent",
        p if p >= 50 => "high",
        p if p <= -10 => "low",
        _ => "normal",
    }
    .to_string()
}

pub fn normalize_task_envelope(input: TaskEnvelopeInput) -> TaskEnvelope {
    let source = normalize_source(input.source);
    let intent = clean(input.intent).unwrap_or_else(|| "agentchat.operator".to_string());
    let project_hint = clean(input.project_hint);
    let customer_hint = clean(input.customer_hint);
    let source_ref = clean(input.source_ref).unwrap_or_else(|| {
        let intent_slug = slug(&intent);
        let intent_slug = if intent_slug.is_empty() {
            "operator-request"
        } else {
            intent_slug.as_str()
        };
        format!("{source}:{intent_slug}")
    });
    let evidence_refs = clean_vec(input.evidence_refs);
    let mut dedupe_keys = clean_vec(input.dedupe_keys);
    dedupe_keys.push(format!("source:{source_ref}"));
    if let Some(customer) = &customer_hint {
        dedupe_keys.push(format!("customer-ref:{customer}:{source_ref}"));
    }
    dedupe_keys = clean_vec(dedupe_keys);

    let mut tags = input.tags;
    tags.extend([
        "persona-assistant".to_string(),
        format!("source:{source}"),
        format!("surface:{source}"),
        format!("intent:{}", slug(&intent)),
    ]);
    if let Some(project) = &project_hint {
        tags.push(format!("project:{project}"));
    }
    if let Some(customer) = &customer_hint {
        tags.push(format!("customer:{customer}"));
    }
    let tags = clean_vec(tags);

    TaskEnvelope {
        schema: TASK_ENVELOPE_SCHEMA,
        source,
        source_ref,
        intent,
        priority: normalize_priority(input.priority),
        project_hint,
        customer_hint,
        evidence_refs,
        dedupe_keys,
        tags,
    }
}

pub fn resolve_envelope_equivalence(envelope: &TaskEnvelope, candidates: &[Value]) -> Value {
    let mut best: Option<Value> = None;
    for candidate in candidates {
        let candidate_keys = candidate
            .get("dedupeKeys")
            .or_else(|| candidate.get("dedupe_keys"))
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let shared = envelope
            .dedupe_keys
            .iter()
            .filter(|key| candidate_keys.contains(key))
            .cloned()
            .collect::<Vec<_>>();
        if !shared.is_empty() {
            best = Some(json!({
                "beadId": candidate.get("beadId").or_else(|| candidate.get("id")).and_then(Value::as_str),
                "rule": "shared_dedupe_key_is_equivalent",
                "confidence": 0.95,
                "sharedKeys": shared,
            }));
            break;
        }
    }

    let decision = if best.is_some() {
        "equivalent_existing_bead"
    } else {
        "new_bead"
    };
    json!({
        "schema": EQUIVALENCE_REPORT_SCHEMA,
        "envelopeSchema": envelope.schema,
        "decision": decision,
        "targetBeadId": best.as_ref().and_then(|b| b.get("beadId")).and_then(Value::as_str),
        "winningRule": best.as_ref().and_then(|b| b.get("rule")).and_then(Value::as_str),
        "confidence": best.as_ref().and_then(|b| b.get("confidence")).and_then(Value::as_f64).unwrap_or(0.0),
        "candidates": best.map(|b| vec![b]).unwrap_or_default(),
        "routingMayProceed": true,
        "humanOverrideAvailable": true,
    })
}

pub fn route_flat_bead(envelope: &TaskEnvelope, equivalence_report: &Value) -> Value {
    let target = equivalence_report
        .get("targetBeadId")
        .and_then(Value::as_str);
    let bead_id = target.map(str::to_string).unwrap_or_else(|| {
        format!(
            "bead-{}-{}-{}",
            slug(
                envelope
                    .customer_hint
                    .as_deref()
                    .or(envelope.project_hint.as_deref())
                    .unwrap_or("workspace")
            ),
            slug(&envelope.intent),
            slug(&envelope.source_ref)
        )
    });
    let mut typed_edges = Vec::new();
    if target.is_some() {
        typed_edges.push(json!({"type": "duplicates", "target": target}));
    }
    if let Some(project) = &envelope.project_hint {
        typed_edges.push(json!({"type": "depends_on", "target": format!("project:{project}")}));
    }
    if !envelope.evidence_refs.is_empty() {
        typed_edges.push(json!({"type": "evidence_for", "target": "workspace_evidence_pack"}));
    }
    if envelope.priority == "urgent" {
        typed_edges.push(json!({"type": "blocks", "target": "ready_work_queue"}));
    }

    json!({
        "schema": BEAD_ROUTING_SCHEMA,
        "beadId": bead_id,
        "mode": if target.is_some() { "attach_to_existing_flat_bead" } else { "create_flat_bead" },
        "routeReason": equivalence_report.get("winningRule").and_then(Value::as_str).unwrap_or("no_equivalent_bead_found"),
        "tags": clean_vec([envelope.tags.clone(), vec!["flat-bead".to_string()]].concat()),
        "typedEdges": typed_edges,
        "routingRules": {
            "project": envelope.project_hint.as_deref().unwrap_or("workspace"),
            "customer": envelope.customer_hint,
            "intent": envelope.intent,
            "priority": envelope.priority,
            "savedViews": SAVED_VIEWS,
        },
        "savedViews": SAVED_VIEWS,
        "allowedTypedEdges": TYPED_EDGES,
        "blockedPatternsRejected": ["swarm_per_intake_channel", "nested_intake_swarms", "subtask_tree_as_source_of_truth"],
        "hierarchyPolicy": "beads_are_flat_nodes; hierarchy_is_tags_typed_edges_filters_and_saved_views",
        "swarmPolicy": "swarms_only_after_bead_routing_for_execution_or_verification",
    })
}

pub fn flat_intake_artifacts(input: TaskEnvelopeInput, candidates: &[Value]) -> Value {
    let envelope = normalize_task_envelope(input);
    let equivalence_report = resolve_envelope_equivalence(&envelope, candidates);
    let bead_routing_decision = route_flat_bead(&envelope, &equivalence_report);
    json!({
        "schema": "company_os.flat_intake_artifacts.v1",
        "task_envelope": envelope,
        "equivalence_report": equivalence_report,
        "bead_routing_decision": bead_routing_decision,
        "swarmPolicy": "swarms_only_after_bead_routing_for_execution_or_verification",
    })
}

pub fn append_flat_bead_capability_refs(raw: Option<Vec<Value>>, artifacts: &Value) -> Vec<Value> {
    const MAX_REFS: usize = 32;
    let mut refs = raw.unwrap_or_default();
    let Some(routing) = artifacts.get("bead_routing_decision") else {
        return refs;
    };
    let bead_id = routing.get("beadId").and_then(Value::as_str);
    let reserved_for_bead = usize::from(bead_id.is_some() && refs.len() < MAX_REFS);
    let label_slots = MAX_REFS.saturating_sub(refs.len() + reserved_for_bead);
    for tag in routing
        .get("tags")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .take(label_slots.min(16))
    {
        refs.push(json!({ "kind": "label", "ref": tag }));
    }
    if let Some(bead_id) = bead_id.filter(|_| refs.len() < MAX_REFS) {
        refs.push(json!({ "kind": "ticket", "ref": bead_id, "role": "flat_bead" }));
    }
    refs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_all_sources_to_one_flat_envelope() {
        for source in ALLOWED_SOURCES {
            let env = normalize_task_envelope(TaskEnvelopeInput {
                source: Some((*source).to_string()),
                source_ref: Some("SHOP-123".to_string()),
                intent: Some("invoice.review".to_string()),
                priority: Some(80),
                project_hint: Some("finance".to_string()),
                customer_hint: Some("acme".to_string()),
                evidence_refs: vec!["statement.pdf".to_string()],
                dedupe_keys: vec![],
                tags: vec![],
            });
            assert_eq!(env.schema, TASK_ENVELOPE_SCHEMA);
            assert_eq!(env.source, *source);
            assert!(
                env.dedupe_keys
                    .contains(&"customer-ref:acme:SHOP-123".to_string())
            );
            assert!(env.tags.contains(&format!("surface:{source}")));
        }
    }

    #[test]
    fn route_keeps_hierarchy_in_tags_edges_and_views() {
        let artifacts = flat_intake_artifacts(
            TaskEnvelopeInput {
                source: Some("email".to_string()),
                source_ref: Some("MSG-1".to_string()),
                intent: Some("invoice.review".to_string()),
                priority: Some(90),
                project_hint: Some("finance".to_string()),
                customer_hint: Some("acme".to_string()),
                evidence_refs: vec!["invoice.pdf".to_string()],
                dedupe_keys: vec![],
                tags: vec![],
            },
            &[],
        );
        let routing = artifacts.get("bead_routing_decision").unwrap();
        assert_eq!(
            routing.get("mode").and_then(Value::as_str),
            Some("create_flat_bead")
        );
        assert!(
            routing
                .get("hierarchyPolicy")
                .and_then(Value::as_str)
                .unwrap()
                .contains("beads_are_flat_nodes")
        );
        assert!(
            routing
                .get("blockedPatternsRejected")
                .and_then(Value::as_array)
                .unwrap()
                .iter()
                .any(|v| v == "swarm_per_intake_channel")
        );
    }

    #[test]
    fn appending_flat_refs_preserves_capability_ref_limit() {
        let artifacts = flat_intake_artifacts(
            TaskEnvelopeInput {
                source: Some("api".to_string()),
                source_ref: Some("EVT-1".to_string()),
                intent: Some("invoice.review".to_string()),
                priority: Some(50),
                project_hint: Some("finance".to_string()),
                customer_hint: Some("acme".to_string()),
                evidence_refs: vec![],
                dedupe_keys: vec![],
                tags: vec![],
            },
            &[],
        );
        let existing = (0..31)
            .map(|i| json!({ "kind": "label", "ref": format!("existing:{i}") }))
            .collect::<Vec<_>>();

        let refs = append_flat_bead_capability_refs(Some(existing), &artifacts);

        assert_eq!(refs.len(), 32);
        assert_eq!(
            refs.last()
                .and_then(|v| v.get("role"))
                .and_then(Value::as_str),
            Some("flat_bead")
        );
    }
}
