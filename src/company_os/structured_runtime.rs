//! Structured concurrency runtime adapter boundary.
//!
//! Company OS now defaults workflow execution to an owned-region model with
//! cancellation and deterministic replay evidence. The optional upstream
//! `asupersync` crate is promoted as the concrete default executor whenever the
//! nightly-only `asupersync-runtime` feature is compiled.

use serde_json::{json, Value};

pub fn structured_runtime_status_json() -> Value {
    let region = super::asupersync_region::AsupersyncRegion::open("runtime-status");
    let promotion = region.runtime_promotion_report();
    json!({
        "schema": "company_os.structured_runtime_status.v1",
        "default_runtime": promotion["default_executor"],
        "default_executor": promotion["default_executor"],
        "owned_region_runtime": true,
        "cancellation_replay_supported": true,
        "runtime_promotion": promotion,
        "asupersync": {
            "status": region.status_label(),
            "dependency_declared": true,
            "feature_enabled": cfg!(feature = "asupersync-runtime"),
            "linked": cfg!(feature = "asupersync-runtime"),
            "promoted_to_default_executor": cfg!(feature = "asupersync-runtime"),
            "stable_owned_region_default": !cfg!(feature = "asupersync-runtime"),
            "adoption_gate": [
                "cancellation correctness regression: cancellation_refuses_new_steps_and_reports_lossless_state",
                "deterministic replay regression: owned_region_replay_is_deterministic",
                "feature promotion regression: runtime_promotion_is_truthful_for_current_feature_gate"
            ],
            "note": if cfg!(feature = "asupersync-runtime") {
                "upstream asupersync is feature-linked and promoted to the default structured executor"
            } else {
                "stable Company OS owned-region runtime is default; upstream asupersync crate promotion requires nightly feature asupersync-runtime"
            }
        },
        "region_probe": region.to_json(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structured_runtime_declares_owned_region_default_and_replay_gates() {
        let status = structured_runtime_status_json();
        assert_eq!(status["schema"], "company_os.structured_runtime_status.v1");
        assert_eq!(status["owned_region_runtime"], true);
        assert_eq!(status["cancellation_replay_supported"], true);
        if cfg!(feature = "asupersync-runtime") {
            assert_eq!(status["default_executor"], "asupersync");
            assert_eq!(status["asupersync"]["promoted_to_default_executor"], true);
        } else {
            assert_eq!(status["default_executor"], "company_os_owned_regions");
            assert_eq!(status["asupersync"]["stable_owned_region_default"], true);
        }
    }
}
