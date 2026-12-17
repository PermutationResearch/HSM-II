//! Closed bound query schema, reusing the unchanged base documentary questions.

use serde_json::{json, Value};
/// Model-facing schema with mandatory integrity-by-model and explicit intake mode.
pub fn query_schema() -> Value {
    let mut schema = crate::property::query_schema();
    schema["properties"]["model"] = json!({"type":"string","enum":[super::MODEL_VERSION]});
    schema["properties"]["freshness"] = json!({"oneOf":[
      {"type":"object","properties":{"mode":{"type":"string","enum":["historical_snapshot"]}},"required":["mode"],"additionalProperties":false},
      {"type":"object","properties":{"mode":{"type":"string","enum":["recent_snapshot"]},"max_age_seconds":{"type":"integer","minimum":1,"maximum":604800}},"required":["mode","max_age_seconds"],"additionalProperties":false}
    ]});
    schema["required"]
        .as_array_mut()
        .expect("base query has required fields")
        .push(json!("freshness"));
    schema
}
