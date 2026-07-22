//! Structured concurrency capability-probe boundary.
//!
//! This status surface exposes an in-memory owned-region compatibility probe.
//! It is not wired to worker dispatch, durable region storage, owned child
//! cleanup, or production cancellation drain/replay. Linking the optional
//! `asupersync` crate keeps feature visibility without promoting the probe to a
//! production executor.

use serde_json::{json, Value};

pub fn structured_runtime_status_json() -> Value {
    let region = super::asupersync_region::AsupersyncRegion::open("runtime-status");
    let promotion = region.runtime_promotion_report();
    json!({
        "schema": "company_os.structured_runtime_status.v1",
        "default_runtime": promotion["default_executor"],
        "default_executor": promotion["default_executor"],
        "default_runtime_status": "compatibility_probe",
        "capability_probe": true,
        "worker_dispatch_wired": false,
        "durable_regions": false,
        "owned_child_cleanup": false,
        "owned_region_runtime": false,
        "cancellation_replay_supported": false,
        "runtime_promotion": promotion,
        "asupersync": {
            "status": region.status_label(),
            "dependency_declared": true,
            "feature_enabled": cfg!(feature = "asupersync-runtime"),
            "linked": cfg!(feature = "asupersync-runtime"),
            "capability_probe": true,
            "worker_dispatch_wired": false,
            "durable_regions": false,
            "owned_child_cleanup": false,
            "cancellation_replay_supported": false,
            "promoted_to_default_executor": false,
            "stable_owned_region_default": false,
            "adoption_gate": [
                "wire owned regions into worker dispatch",
                "persist durable region ownership and replay state",
                "own and clean up child processes",
                "implement production cancellation drain and replay"
            ],
            "note": "in-memory compatibility probe only; feature linkage does not provide production worker wiring or executor promotion"
        },
        "region_probe": region.to_json(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structured_runtime_reports_worker_wiring_truthfully() {
        let status = structured_runtime_status_json();
        assert_eq!(status["capability_probe"], true);
        assert_eq!(status["worker_dispatch_wired"], false);
        assert_eq!(status["durable_regions"], false);
        assert_eq!(status["owned_child_cleanup"], false);
        assert_eq!(status["cancellation_replay_supported"], false);
        assert_eq!(status["default_executor"], "company_os_owned_regions");
        assert_eq!(status["default_runtime_status"], "compatibility_probe");
        assert_eq!(status["asupersync"]["promoted_to_default_executor"], false);
        assert_eq!(
            status["runtime_promotion"]["asupersync_promoted_to_default_executor"],
            false
        );
        assert_eq!(status["runtime_promotion"]["owned_region_runtime"], false);
        assert_eq!(
            status["region_probe"]["asupersync_promoted_to_default_executor"],
            false
        );
        assert_eq!(status["region_probe"]["owned_region_runtime"], false);
    }

    #[test]
    fn structured_runtime_retains_cfg_visibility_without_production_promotion() {
        let status = structured_runtime_status_json();
        assert_eq!(status["schema"], "company_os.structured_runtime_status.v1");
        assert_eq!(status["owned_region_runtime"], false);
        assert_eq!(status["cancellation_replay_supported"], false);
        assert_eq!(status["default_executor"], "company_os_owned_regions");
        assert_eq!(status["default_runtime_status"], "compatibility_probe");
        assert_eq!(
            status["asupersync"]["feature_enabled"],
            cfg!(feature = "asupersync-runtime")
        );
        assert_eq!(
            status["asupersync"]["linked"],
            cfg!(feature = "asupersync-runtime")
        );
        assert_eq!(status["asupersync"]["promoted_to_default_executor"], false);
    }
}
