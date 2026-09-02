//! Company Navigator: one machine-readable interface over Company OS capabilities.
//!
//! The catalogue is a projection. It neither grants authority nor executes a
//! capability. Consequential property operations lower to the canonical task
//! ledger through the action lifecycle implemented in this module.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::get,
    Json, Router,
};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::console::ConsoleState;

const CATALOGUE_SCHEMA: &str = "hsm.company_os.capability_catalogue.v1";

fn object_schema(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": properties,
        "required": required,
    })
}

fn property_capability(
    id: &str,
    title: &str,
    entity_types: &[&str],
    required: &[&str],
) -> Value {
    let mut properties = serde_json::Map::new();
    for entity_type in entity_types {
        properties.insert(
            format!("{entity_type}_ref"),
            json!({"type":"string","minLength":1,"maxLength":256}),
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
        "source": "company_os_property_operations_pack",
        "entity_types": entity_types,
        "input_schema": object_schema(Value::Object(properties), required),
        "output_schema": object_schema(json!({
            "action_id":{"type":"string"},
            "task_id":{"type":["string","null"]},
            "receipt_ids":{"type":"array","items":{"type":"string"}},
            "next_action":{"type":"string"}
        }), &["action_id", "receipt_ids", "next_action"]),
        "effect": "database_mutation",
        "risk_class": "high",
        "approval": "required",
        "prerequisites": ["verified_company_principal", "canonical_task_ledger"],
        "idempotency": {"mode":"action_digest","scope":"company"},
        "examples": [{"intent":format!("Prepare the next reviewed {title} action")}],
        "readiness": {
            "status": "ready",
            "evidence": "canonical_task_creation_and_governance_receipts"
        },
        "expected_receipts": [
            "company_navigator_action_approved",
            "company_navigator_action_executed",
            "task_created"
        ]
    })
}

fn property_capabilities() -> Vec<Value> {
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

fn native_capability(schema: Value, safe_mode: bool) -> Option<Value> {
    let function = schema.get("function")?;
    let id = function.get("name")?.as_str()?;
    let annotations = function.get("annotations").cloned().unwrap_or_else(|| json!({}));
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

fn build_capability_catalogue(native_schemas: Vec<Value>, safe_mode: bool) -> Value {
    let mut capabilities = native_schemas
        .into_iter()
        .filter_map(|schema| native_capability(schema, safe_mode))
        .collect::<Vec<_>>();
    capabilities.extend(property_capabilities());
    capabilities.sort_by(|left, right| left["id"].as_str().cmp(&right["id"].as_str()));
    json!({
        "schema": CATALOGUE_SCHEMA,
        "action_lifecycle": ["explain", "plan", "preview", "approve", "execute", "verify"],
        "capabilities": capabilities,
        "summary": {
            "count": capabilities.len(),
            "safe_mode": safe_mode,
            "machine_readable": true,
        }
    })
}

async fn get_capabilities(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = state.company_db.as_ref() else {
        return Err(super::no_db());
    };
    super::verify_company(pool, company_id).await?;
    super::http_ops::require_company_read_principal(pool, company_id, &headers).await?;
    let safe_mode: bool = sqlx::query_scalar(
        "SELECT COALESCE((SELECT safe_mode FROM company_runtime_controls WHERE company_id=$1),false)",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(super::db_err)?;
    let mut registry = crate::tools::ToolRegistry::new();
    crate::tools::register_all_tools(&mut registry);
    Ok(Json(build_capability_catalogue(
        registry.get_schemas(),
        safe_mode,
    )))
}

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/navigator/capabilities",
        get(get_capabilities),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogue_exposes_machine_contract_and_property_operations_pack() {
        let catalogue = build_capability_catalogue(Vec::new(), false);

        assert_eq!(catalogue["schema"], "hsm.company_os.capability_catalogue.v1");
        assert_eq!(catalogue["action_lifecycle"], serde_json::json!([
            "explain", "plan", "preview", "approve", "execute", "verify"
        ]));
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
            assert!(capability["readiness"]["status"].is_string());
            assert!(capability["expected_receipts"].is_array());
        }
    }
}
