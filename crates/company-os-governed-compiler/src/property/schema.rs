//! Model-facing closed question schema, owned by the compiler rather than duplicated tools.

use serde_json::{json, Value};

/// Closed JSON Schema for the exact typed property query vocabulary.
pub fn query_schema() -> Value {
    let id = json!({"type":"string","minLength":1,"maxLength":160});
    let invoice = json!({"type":"object","properties":{"supplier_key":id,"invoice_number":id},"required":["supplier_key","invoice_number"],"additionalProperties":false});
    let units = json!({"type":"array","items":id,"maxItems":500,"uniqueItems":true});
    let variants = [
        (
            "selected_invoice_reconciliation",
            json!({"invoices":{"type":"array","items":invoice,"minItems":1,"maxItems":500,"uniqueItems":true}}),
            vec!["invoices"],
        ),
        (
            "invoice_payment_review",
            json!({"invoice":invoice}),
            vec!["invoice"],
        ),
        (
            "heating_annex_coverage",
            json!({"annex_key":id,"units":units}),
            vec!["annex_key", "units"],
        ),
        (
            "dated_intercom_observations",
            json!({"units":units,"through_date":{"type":"string","format":"date"}}),
            vec!["units", "through_date"],
        ),
        (
            "incident_associations",
            json!({"units":units}),
            vec!["units"],
        ),
        ("current_pending_count", json!({}), vec![]),
        ("current_open_claim_count", json!({}), vec![]),
        (
            "payment_action",
            json!({"invoice":invoice}),
            vec!["invoice"],
        ),
    ];
    let variants:Vec<_> = variants.into_iter().map(|(kind,mut properties,fields)| {
        properties["kind"] = json!({"type":"string","enum":[kind]});
        let required:Vec<_> = ["kind"].into_iter().chain(fields).collect();
        json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})
    }).collect();
    json!({"type":"object","properties":{"model":{"type":"string","enum":[super::MODEL_VERSION]},"snapshot_id":{"type":"string","format":"uuid"},"building_key":id,"question":{"oneOf":variants}},"required":["model","snapshot_id","building_key","question"],"additionalProperties":false})
}
