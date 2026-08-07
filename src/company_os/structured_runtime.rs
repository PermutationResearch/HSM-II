//! Structured concurrency candidate boundary.
//!
//! The optional asupersync feature now wires real `Runtime`/`Cx` cancellation
//! and drain into the external coding-worker lane. It remains an operator-gated
//! candidate: durable replay, held-out promotion evidence, and independent
//! review are still required before any default-runtime change.

use serde_json::{json, Value};

pub fn structured_runtime_status_json() -> Value {
    let region = super::asupersync_region::AsupersyncRegion::open("runtime-status");
    let promotion = region.runtime_promotion_report();
    let candidate_requested = std::env::var("HSM_ASUPERSYNC_RUNTIME")
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false);
    let candidate_compiled = cfg!(feature = "asupersync-runtime");
    let candidate_active = candidate_compiled && candidate_requested;
    json!({
        "schema": "company_os.structured_runtime_status.v1",
        "default_runtime": promotion["default_executor"],
        "default_executor": promotion["default_executor"],
        "default_runtime_status": if candidate_active { "experimental_candidate" } else { "compatibility_probe" },
        "capability_probe": true,
        "worker_dispatch_wired": candidate_active,
        "coding_worker_adapter_wired": candidate_compiled,
        "durable_regions": false,
        "durable_region_identity": candidate_active,
        "durable_replay": candidate_active,
        "owned_child_cleanup": candidate_active,
        "owned_region_runtime": candidate_active,
        "cancellation_replay_supported": false,
        "runtime_promotion": promotion,
        "asupersync": {
            "status": region.status_label(),
            "dependency_declared": true,
            "feature_enabled": cfg!(feature = "asupersync-runtime"),
            "linked": cfg!(feature = "asupersync-runtime"),
            "capability_probe": true,
            "worker_dispatch_wired": candidate_active,
            "coding_worker_adapter_wired": candidate_compiled,
            "durable_regions": false,
            "durable_region_identity": candidate_active,
            "durable_replay": candidate_active,
            "owned_child_cleanup": candidate_active,
            "cancellation_replay_supported": false,
            "promoted_to_default_executor": false,
            "stable_owned_region_default": false,
            "adoption_gate": [
                "implement durable cancellation replay",
                "produce held-out baseline/candidate evidence",
                "obtain independent security and rollback review"
            ],
            "note": if candidate_active {
                "experimental coding-worker adapter active; Tokio remains the default and promotion is not approved"
            } else if candidate_compiled {
                "real coding-worker adapter compiled but inactive; set HSM_ASUPERSYNC_RUNTIME=1 only for governed candidate runs"
            } else {
                "compatibility probe only; compile asupersync-runtime before requesting candidate execution"
            }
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
        assert_eq!(status["durable_replay"], false);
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
