//! Structured concurrency runtime adapter boundary.
//!
//! Company OS defaults to Tokio today. asupersync is treated as an experimental
//! adapter lane until cancellation/replay/cost evals prove it should own worker
//! execution or snapshot serving.

use serde_json::{json, Value};

pub fn structured_runtime_status_json() -> Value {
    let requested = std::env::var("HSM_ASUPERSYNC_RUNTIME")
        .ok()
        .map(|s| matches!(s.trim(), "1" | "true" | "TRUE" | "yes" | "on"))
        .unwrap_or(false);
    json!({
        "default_runtime": "tokio",
        "asupersync": {
            "requested": requested,
            "status": if requested { "experimental_adapter_requested" } else { "not_enabled" },
            "dependency": "not_linked_by_default",
            "adoption_gate": [
                "cancellation correctness eval",
                "deterministic replay eval",
                "snapshot-serving throughput benchmark",
                "tool-execution cost benchmark"
            ]
        }
    })
}
