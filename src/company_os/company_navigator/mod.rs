//! Company Navigator: one machine-readable interface over Company OS capabilities.
//!
//! The catalogue is a projection. It neither grants authority nor executes a
//! capability. Consequential work lowers to the canonical task ledger through
//! the action lifecycle (`explain → plan → preview → approve → execute →
//! verify`). Every lifecycle step is a governance receipt keyed by the action
//! digest, so the navigator owns no table, no dashboard, and no execution
//! path of its own: tenant admission, `SCOPE_TASKS` authority,
//! `create_task_tx`, and `governance_events` are the only substrate.
//!
//! Submodules:
//! - [`context`]  — cross-domain entity resolver over canonical tables.
//! - [`lifecycle`] — receipt-backed action lifecycle and capability gaps.
//! - [`coverage`] — coverage/freshness map (what is known, stale, or blocked).

mod context;
mod coverage;
mod lifecycle;
#[cfg(test)]
mod tests;

pub(crate) use coverage::coverage_map;
pub(crate) use lifecycle::{
    execute_action_tx, RECEIPT_APPROVED, RECEIPT_EXECUTED, RECEIPT_GAP, RECEIPT_PLANNED,
    RECEIPT_REJECTED, SUBJECT_ACTION, SUBJECT_GAP,
};

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::console::ConsoleState;

pub(crate) type ApiError = (StatusCode, Json<Value>);

pub(crate) const CATALOGUE_SCHEMA: &str = "hsm.company_os.capability_catalogue.v1";
pub(crate) const ACTION_LIFECYCLE: [&str; 6] =
    ["explain", "plan", "preview", "approve", "execute", "verify"];
pub(crate) const PROPERTY_PACK_SOURCE: &str = "company_os_property_operations_pack";
const NAVIGATOR_SOURCE: &str = "company_navigator";
const LOWERING_CANONICAL_TASK: &str = "canonical_task";
const LOWERING_TOOL_EXECUTION: &str = "tool_execution";
const LOWERING_READ_ONLY: &str = "read_only_projection";

fn object_schema(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": properties,
        "required": required,
    })
}

fn routes(company_id: Option<Uuid>) -> Value {
    let base = match company_id {
        Some(id) => format!("/api/company/companies/{id}/navigator"),
        None => "/api/company/companies/{company_id}/navigator".to_string(),
    };
    json!({
        "capabilities": format!("{base}/capabilities"),
        "explain": format!("{base}/capabilities/{{capability_id}}/explain"),
        "context": format!("{base}/context?ref={{entity_ref}}"),
        "coverage": format!("{base}/coverage"),
        "actions": {
            "list": format!("{base}/actions"),
            "plan": format!("{base}/actions/plan"),
            "get": format!("{base}/actions/{{action_id}}"),
            "preview": format!("{base}/actions/{{action_id}}/preview"),
            "approve": format!("{base}/actions/{{action_id}}/approve"),
            "execute": format!("{base}/actions/{{action_id}}/execute"),
            "verify": format!("{base}/actions/{{action_id}}/verify"),
        },
        "outcome_radar": format!("/api/company/companies/{}/intelligence/outcome-radar",
            company_id.map(|id| id.to_string()).unwrap_or_else(|| "{company_id}".into())),
    })
}

fn property_capability(id: &str, title: &str, entity_types: &[&str], required: &[&str]) -> Value {
    let mut properties = serde_json::Map::new();
    for entity_type in entity_types {
        properties.insert(
            format!("{entity_type}_ref"),
            json!({
                "type":"string","minLength":1,"maxLength":256,
                "description": format!("Canonical `{entity_type}:<selector>` reference or a bare selector.")
            }),
        );
    }
    properties.insert(
        "intent".into(),
        json!({"type":"string","minLength":1,"maxLength":4000}),
    );
    properties.insert(
        "evidence_refs".into(),
        json!({"type":"array","maxItems":32,"items":{"type":"string","maxLength":512}}),
    );
    json!({
        "id": id,
        "version": "1",
        "title": title,
        "description": format!("Create governed {title} work with canonical entity bindings, evidence, approval, and verification."),
        "source": PROPERTY_PACK_SOURCE,
        "entity_types": entity_types,
        "input_schema": object_schema(Value::Object(properties), required),
        "output_schema": object_schema(json!({
            "schema":{"type":"string","const": lifecycle::ACTION_SCHEMA},
            "action_id":{"type":"string"},
            "step":{"type":"string","enum": ACTION_LIFECYCLE},
            "status":{"type":"string"},
            "entity_bindings":{"type":"array"},
            "changed_state":{"type":"object"},
            "evidence":{"type":"object"},
            "receipt_ids":{"type":"array","items":{"type":"string"}},
            "approval":{"type":"object"},
            "next_action":{"type":"string"}
        }), &["schema", "action_id", "step", "status", "entity_bindings", "changed_state", "evidence", "receipt_ids", "approval", "next_action"]),
        "effect": "database_mutation",
        "risk_class": "high",
        "approval": "required",
        "lowering": LOWERING_CANONICAL_TASK,
        "prerequisites": ["verified_company_principal", "canonical_task_ledger"],
        "idempotency": {"mode":"action_digest","scope":"company"},
        "examples": [{"intent":format!("Prepare the next reviewed {title} action")}],
        "readiness": {
            "status": "ready",
            "evidence": "canonical_task_creation_and_governance_receipts"
        },
        "expected_receipts": [
            lifecycle::RECEIPT_PLANNED,
            lifecycle::RECEIPT_PREVIEWED,
            lifecycle::RECEIPT_APPROVED,
            lifecycle::RECEIPT_EXECUTED,
            "task_created",
            lifecycle::RECEIPT_VERIFIED
        ]
    })
}

/// The Gestion Velora post-sale operating pack. Every capability lowers to
/// one canonical task through the lifecycle; property entities are bound by
/// reference because Company OS has no property store (see `context::DOMAINS`).
pub(crate) fn property_capabilities() -> Vec<Value> {
    vec![
        property_capability(
            "property.portfolio.context",
            "portfolio context review",
            &["property"],
            &["property_ref", "intent"],
        ),
        property_capability(
            "property.lease.renewal",
            "lease renewal",
            &["property", "unit", "lease", "resident"],
            &["property_ref", "lease_ref", "intent"],
        ),
        property_capability(
            "property.resident.followup",
            "resident follow-up",
            &["property", "unit", "resident"],
            &["property_ref", "resident_ref", "intent"],
        ),
        property_capability(
            "property.maintenance.triage",
            "maintenance triage",
            &["property", "unit", "resident", "vendor"],
            &["property_ref", "intent"],
        ),
        property_capability(
            "property.vendor.coordinate",
            "vendor coordination",
            &["property", "unit", "vendor"],
            &["property_ref", "vendor_ref", "intent"],
        ),
        property_capability(
            "property.inspection.schedule",
            "inspection scheduling",
            &["property", "unit", "inspection"],
            &["property_ref", "intent"],
        ),
        property_capability(
            "property.finance.review",
            "rent and invoice review",
            &["property", "unit", "resident", "invoice"],
            &["property_ref", "intent"],
        ),
        property_capability(
            "property.compliance.deadline",
            "compliance deadline",
            &["property", "compliance"],
            &["property_ref", "intent"],
        ),
        property_capability(
            "property.incident.respond",
            "property incident response",
            &["property", "unit", "resident", "vendor", "incident"],
            &["property_ref", "intent"],
        ),
    ]
}

fn read_capability(
    id: &str,
    title: &str,
    description: &str,
    input: Value,
    required: &[&str],
) -> Value {
    json!({
        "id": id,
        "version": "1",
        "title": title,
        "description": description,
        "source": NAVIGATOR_SOURCE,
        "entity_types": context::DOMAINS.iter().map(|d| d.domain).collect::<Vec<_>>(),
        "input_schema": object_schema(input, required),
        "output_schema": object_schema(json!({"schema":{"type":"string"}}), &["schema"]),
        "effect": "read_only",
        "risk_class": "low",
        "approval": "none",
        "lowering": LOWERING_READ_ONLY,
        "prerequisites": ["verified_company_principal"],
        "idempotency": {"mode":"pure_read","scope":"company"},
        "examples": [],
        "readiness": {"status": "ready", "evidence": "canonical_tables_and_governance_events"},
        "expected_receipts": []
    })
}

fn navigator_capabilities() -> Vec<Value> {
    vec![
        read_capability(
            "navigator.context",
            "entity context",
            "Resolve one canonical reference (or a text query) into the joined client → request → task → message → order/ticket/invoice → action context, with aliases and store coverage.",
            json!({
                "ref": {"type":"string","maxLength":320,"description":"`<domain>:<selector>` e.g. client:email:jane@example.com, task:<uuid>, property:velora-12"},
                "q": {"type":"string","maxLength":200}
            }),
            &[],
        ),
        read_capability(
            "navigator.coverage",
            "coverage and freshness map",
            "What Company OS knows, which connector or source last synchronized successfully, what cannot currently be performed, and why.",
            json!({}),
            &[],
        ),
    ]
}

fn native_capability(schema: Value, safe_mode: bool) -> Option<Value> {
    let function = schema.get("function")?;
    let id = function.get("name")?.as_str()?;
    let annotations = function
        .get("annotations")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let effect = annotations
        .get("effect")
        .and_then(Value::as_str)
        .unwrap_or("unclassified_mutation");
    let denied_by_safe_mode = safe_mode && effect != "read_only";
    Some(json!({
        "id": id,
        "version": function.get("version").cloned().unwrap_or_else(|| json!("1")),
        "title": id.replace('_', " "),
        "description": function.get("description").cloned().unwrap_or_else(|| json!("")),
        "source": "native_tool_registry",
        "entity_types": ["company"],
        "input_schema": function.get("parameters").cloned().unwrap_or_else(|| object_schema(json!({}), &[])),
        "output_schema": function.get("output_schema").cloned().filter(|value| !value.is_null()).unwrap_or_else(|| object_schema(json!({"result":{}}), &[])),
        "effect": effect,
        "risk_class": match effect {
            "read_only" => "low",
            "network_request" => "medium",
            "file_modification" | "database_mutation" | "code_execution" | "notification" => "high",
            _ => "critical",
        },
        "approval": annotations.get("approval").cloned().unwrap_or_else(|| json!("denied")),
        "lowering": LOWERING_TOOL_EXECUTION,
        "prerequisites": annotations.get("permissions").cloned().unwrap_or_else(|| json!([])),
        "idempotency": {"mode":"tool_defined","scope":"company_task_run"},
        "examples": function.get("examples").cloned().unwrap_or_else(|| json!([])),
        "readiness": {
            "status": if denied_by_safe_mode { "blocked_safe_mode" } else { "registered" },
            "evidence": "native_tool_descriptor",
            "descriptor_hash": function.get("descriptor_hash").cloned().unwrap_or(Value::Null),
        },
        "expected_receipts": ["tool_execution_started", "tool_execution_settled"]
    }))
}

pub(crate) fn build_capability_catalogue(native_schemas: Vec<Value>, safe_mode: bool) -> Value {
    let mut capabilities = native_schemas
        .into_iter()
        .filter_map(|schema| native_capability(schema, safe_mode))
        .collect::<Vec<_>>();
    capabilities.extend(property_capabilities());
    capabilities.extend(navigator_capabilities());
    if safe_mode {
        for capability in &mut capabilities {
            if capability["lowering"] == LOWERING_CANONICAL_TASK {
                capability["readiness"]["status"] = json!("blocked_safe_mode");
            }
        }
    }
    capabilities.sort_by(|left, right| left["id"].as_str().cmp(&right["id"].as_str()));
    json!({
        "schema": CATALOGUE_SCHEMA,
        "action_lifecycle": ACTION_LIFECYCLE,
        "action_envelope_schema": lifecycle::ACTION_SCHEMA,
        "routes": routes(None),
        "capabilities": capabilities,
        "summary": {
            "count": capabilities.len(),
            "safe_mode": safe_mode,
            "machine_readable": true,
            "lowerings": [LOWERING_CANONICAL_TASK, LOWERING_TOOL_EXECUTION, LOWERING_READ_ONLY],
        }
    })
}

/// A capability the navigator lifecycle can lower into a canonical task.
pub(crate) fn find_lowerable_capability(id: &str) -> Option<Value> {
    property_capabilities()
        .into_iter()
        .find(|capability| capability["id"] == id)
}

fn native_schemas() -> Vec<Value> {
    let mut registry = crate::tools::ToolRegistry::new();
    crate::tools::register_all_tools(&mut registry);
    registry.get_schemas()
}

fn catalogue_entry(id: &str, safe_mode: bool) -> Option<Value> {
    build_capability_catalogue(native_schemas(), safe_mode)["capabilities"]
        .as_array()?
        .iter()
        .find(|capability| capability["id"] == id)
        .cloned()
}

pub(crate) async fn safe_mode_enabled(pool: &PgPool, company_id: Uuid) -> Result<bool, ApiError> {
    // `company_runtime_controls` is tenant-isolated by row-level security;
    // read it the way Capability Home does, inside a tenant-bound transaction.
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| crate::company_os::db_err("navigator safe mode begin", error))?;
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .map_err(|error| {
            crate::company_os::tenant_context_db_err("navigator safe mode tenant", error)
        })?;
    let enabled: bool = sqlx::query_scalar(
        "SELECT COALESCE((SELECT safe_mode FROM company_runtime_controls WHERE company_id=$1),false)",
    )
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| crate::company_os::db_err("navigator safe mode lookup", error))?;
    tx.commit()
        .await
        .map_err(|error| crate::company_os::db_err("navigator safe mode commit", error))?;
    Ok(enabled)
}

async fn read_gate(
    state: &ConsoleState,
    company_id: Uuid,
    headers: &HeaderMap,
) -> Result<PgPool, ApiError> {
    let Some(pool) = state.company_db.as_ref() else {
        return Err(crate::company_os::no_db());
    };
    crate::company_os::verify_company(pool, company_id).await?;
    crate::company_os::http_ops::require_company_read_principal(pool, company_id, headers).await?;
    Ok(pool.clone())
}

async fn get_capabilities(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let pool = read_gate(&state, company_id, &headers).await?;
    let safe_mode = safe_mode_enabled(&pool, company_id).await?;
    let mut catalogue = build_capability_catalogue(native_schemas(), safe_mode);
    catalogue["company_id"] = json!(company_id);
    catalogue["routes"] = routes(Some(company_id));
    Ok(Json(catalogue))
}

/// `explain`: what a capability does, what it needs, who must approve, and
/// which receipts prove it ran. Pure projection; records nothing.
async fn explain_capability(
    State(state): State<ConsoleState>,
    Path((company_id, capability_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let pool = read_gate(&state, company_id, &headers).await?;
    let safe_mode = safe_mode_enabled(&pool, company_id).await?;
    let Some(capability) = catalogue_entry(&capability_id, safe_mode) else {
        return Err(crate::company_os::not_found(
            "capability not in the catalogue",
        ));
    };
    let lowering = capability["lowering"]
        .as_str()
        .unwrap_or(LOWERING_TOOL_EXECUTION);
    let lifecycle_available = lowering == LOWERING_CANONICAL_TASK;
    let entity_types = capability["entity_types"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|value| value.as_str().map(str::to_owned))
        .map(|kind| {
            let store = context::domain(&kind);
            json!({
                "kind": kind,
                "store": store.map(|d| d.store),
                "status": store.map(|d| d.status.as_str()).unwrap_or("unknown"),
                // Mirrors resolve_binding: only StoreStatus::Available ever
                // resolves against a canonical row there (Unavailable and
                // Computed both short-circuit to "by_reference", and an
                // entity kind with no known domain at all -- `store: None`,
                // e.g. native-tool schemas that hardcode "company" -- can
                // never resolve either).
                "binding": if store.is_some_and(|d| d.status == context::StoreStatus::Available) {
                    "resolved"
                } else {
                    "by_reference"
                },
            })
        })
        .collect::<Vec<_>>();
    Ok(Json(json!({
        "schema": "hsm.company_os.navigator_explain.v1",
        "company_id": company_id,
        "step": "explain",
        "capability": capability,
        "entity_types": entity_types,
        "lifecycle": if lifecycle_available {
            json!({
                "available": true,
                "steps": ACTION_LIFECYCLE,
                "approval": capability["approval"],
                "separation_of_duties": "the planning principal cannot approve its own action; approval requires an active owner/admin",
                "execution": "one canonical task through create_task_tx, deduplicated by the action digest",
                "routes": routes(Some(company_id))["actions"],
            })
        } else {
            json!({
                "available": false,
                "reason": match lowering {
                    LOWERING_READ_ONLY => "read-only projection; call the route directly",
                    _ => "native tools execute through the governed run capability path, not the navigator task lifecycle",
                },
                "routes": routes(Some(company_id)),
            })
        },
        "readiness": capability["readiness"],
        "safe_mode": safe_mode,
        "expected_receipts": capability["expected_receipts"],
    })))
}

#[derive(Debug, Default, Deserialize)]
struct ContextQuery {
    #[serde(default, rename = "ref")]
    reference: Option<String>,
    #[serde(default)]
    q: Option<String>,
}

async fn get_context(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Query(query): Query<ContextQuery>,
) -> Result<Json<Value>, ApiError> {
    let pool = read_gate(&state, company_id, &headers).await?;
    match (query.reference, query.q) {
        (Some(reference), _) => context::resolve_context(&pool, company_id, &reference)
            .await
            .map(Json),
        (None, Some(q)) => context::search_context(&pool, company_id, &q)
            .await
            .map(Json),
        (None, None) => Err(crate::company_os::bad_request(
            "provide `ref=<domain>:<selector>` or `q=<text>`",
        )),
    }
}

async fn get_coverage(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let pool = read_gate(&state, company_id, &headers).await?;
    let mut map = coverage_map(&pool, company_id).await?;
    map["routes"] = routes(Some(company_id));
    Ok(Json(map))
}

pub(crate) fn router() -> Router<ConsoleState> {
    let base = "/api/company/companies/:company_id/navigator";
    Router::new()
        .route(&format!("{base}/capabilities"), get(get_capabilities))
        .route(
            &format!("{base}/capabilities/:capability_id/explain"),
            get(explain_capability),
        )
        .route(&format!("{base}/context"), get(get_context))
        .route(&format!("{base}/coverage"), get(get_coverage))
        .route(&format!("{base}/actions"), get(lifecycle::list_actions))
        .route(
            &format!("{base}/actions/plan"),
            post(lifecycle::plan_action),
        )
        .route(
            &format!("{base}/actions/:action_id"),
            get(lifecycle::get_action),
        )
        .route(
            &format!("{base}/actions/:action_id/preview"),
            post(lifecycle::preview_action),
        )
        .route(
            &format!("{base}/actions/:action_id/approve"),
            post(lifecycle::approve_action),
        )
        .route(
            &format!("{base}/actions/:action_id/execute"),
            post(lifecycle::execute_action),
        )
        .route(
            &format!("{base}/actions/:action_id/verify"),
            post(lifecycle::verify_action),
        )
}

#[cfg(test)]
mod catalogue_tests {
    use super::*;

    #[test]
    fn catalogue_exposes_machine_contract_and_property_operations_pack() {
        let catalogue = build_capability_catalogue(Vec::new(), false);

        assert_eq!(
            catalogue["schema"],
            "hsm.company_os.capability_catalogue.v1"
        );
        assert_eq!(
            catalogue["action_lifecycle"],
            serde_json::json!(["explain", "plan", "preview", "approve", "execute", "verify"])
        );
        assert_eq!(
            catalogue["action_envelope_schema"],
            lifecycle::ACTION_SCHEMA
        );
        assert!(catalogue["routes"]["actions"]["plan"].is_string());
        let capabilities = catalogue["capabilities"].as_array().unwrap();
        for required in [
            "property.portfolio.context",
            "property.lease.renewal",
            "property.resident.followup",
            "property.maintenance.triage",
            "property.vendor.coordinate",
            "property.inspection.schedule",
            "property.finance.review",
            "property.compliance.deadline",
            "property.incident.respond",
        ] {
            let capability = capabilities
                .iter()
                .find(|capability| capability["id"] == required)
                .unwrap_or_else(|| panic!("missing {required}"));
            assert!(capability["input_schema"].is_object());
            assert!(capability["output_schema"].is_object());
            assert!(capability["effect"].is_string());
            assert!(capability["approval"].is_string());
            assert_eq!(capability["lowering"], LOWERING_CANONICAL_TASK);
            assert!(capability["readiness"]["status"].is_string());
            assert!(capability["expected_receipts"].is_array());
        }
        assert!(capabilities.iter().any(|c| c["id"] == "navigator.context"));
        assert!(capabilities.iter().any(|c| c["id"] == "navigator.coverage"));
    }

    #[test]
    fn safe_mode_blocks_canonical_task_lowering_in_the_catalogue() {
        let catalogue = build_capability_catalogue(Vec::new(), true);
        let lease = catalogue["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .find(|capability| capability["id"] == "property.lease.renewal")
            .unwrap();
        assert_eq!(lease["readiness"]["status"], "blocked_safe_mode");
        assert_eq!(catalogue["summary"]["safe_mode"], true);
    }

    #[test]
    fn native_descriptors_are_classified_without_granting_authority() {
        let schema = json!({
            "type": "function",
            "function": {
                "name": "read_file",
                "description": "Read a file",
                "parameters": {"type":"object","properties":{}},
                "annotations": {"effect": "read_only", "approval": "auto"}
            }
        });
        let catalogue = build_capability_catalogue(vec![schema], true);
        let read = catalogue["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .find(|capability| capability["id"] == "read_file")
            .unwrap();
        assert_eq!(read["risk_class"], "low");
        assert_eq!(read["lowering"], LOWERING_TOOL_EXECUTION);
        assert_eq!(read["readiness"]["status"], "registered");
        assert!(find_lowerable_capability("read_file").is_none());
    }
}
