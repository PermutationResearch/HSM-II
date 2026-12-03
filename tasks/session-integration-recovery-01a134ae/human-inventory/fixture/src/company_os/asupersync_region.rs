//! In-memory asupersync-style owned-region capability probe.
//!
//! NIF resource: `ResourceArc<AsupersyncRegion>` when Rustler path is enabled.
//! The handle demonstrates in-process region lifecycle, cancellation, and event
//! replay only. It is not connected to Company OS worker dispatch, durable
//! regions, child-process ownership, or production cancellation drain/replay.
//! The optional feature reports only that the upstream crate is linked.

use serde_json::{json, Value};
use uuid::Uuid;

#[cfg(feature = "asupersync-runtime")]
fn asupersync_link_probe() -> Value {
    json!({
        "crate": "asupersync",
        "budget_type": std::any::type_name::<asupersync::types::Budget>(),
        "outcome_type": std::any::type_name::<asupersync::types::Outcome<(), ()>>(),
        "region_id_type": std::any::type_name::<asupersync::types::RegionId>(),
        "try_trait_v2_source": "asupersync 0.3.9 crate attribute",
    })
}

#[cfg(not(feature = "asupersync-runtime"))]
fn asupersync_link_probe() -> Value {
    json!({
        "crate": "asupersync",
        "linked": false,
        "try_trait_v2_source": "requires nightly cargo check with --features asupersync-runtime",
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegionStatus {
    /// The in-memory Company OS compatibility probe is active.
    Active,
    /// The optional upstream crate is linked; production wiring is still absent.
    UpstreamLinked,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegionEvent {
    pub seq: u64,
    pub kind: String,
    pub label: String,
    pub payload: Value,
}

/// In-memory region probe for supervised workflow-step semantics.
#[derive(Debug, Clone)]
pub struct AsupersyncRegion {
    pub region_id: Uuid,
    pub label: String,
    pub status: RegionStatus,
    events: Vec<RegionEvent>,
    next_seq: u64,
}

impl AsupersyncRegion {
    pub fn open(label: impl Into<String>) -> Self {
        let label = label.into();
        let status = if cfg!(feature = "asupersync-runtime") {
            RegionStatus::UpstreamLinked
        } else {
            RegionStatus::Active
        };
        let mut region = Self {
            region_id: Uuid::new_v4(),
            label,
            status,
            events: Vec::new(),
            next_seq: 0,
        };
        region.record_event("region_open", "runtime", json!({}));
        region
    }

    pub fn record_step(
        &mut self,
        label: impl Into<String>,
        payload: Value,
    ) -> Result<Value, String> {
        if self.status == RegionStatus::Cancelled {
            return Err("region is cancelled; refusing new step".to_string());
        }
        Ok(self.record_event("step", label, payload))
    }

    fn record_event(&mut self, kind: &str, label: impl Into<String>, payload: Value) -> Value {
        let event = RegionEvent {
            seq: self.next_seq,
            kind: kind.to_string(),
            label: label.into(),
            payload,
        };
        self.next_seq += 1;
        self.events.push(event.clone());
        json!({
            "seq": event.seq,
            "kind": event.kind,
            "label": event.label,
            "payload": event.payload,
        })
    }

    pub fn replay(&self) -> Value {
        let events = self
            .events
            .iter()
            .map(|event| {
                json!({
                    "seq": event.seq,
                    "kind": event.kind,
                    "label": event.label,
                    "payload": event.payload,
                })
            })
            .collect::<Vec<_>>();
        json!({
            "schema": "company_os.asupersync_region_replay.v1",
            "region_id": self.region_id,
            "event_count": events.len(),
            "events": events,
            "deterministic_order": "seq_ascending",
            "replay_supported": true,
            "production_replay_supported": false,
            "scope": "in_memory_capability_probe",
        })
    }

    fn asupersync_feature_linked() -> bool {
        cfg!(feature = "asupersync-runtime")
    }

    fn runtime_name(&self) -> &'static str {
        "company_os_owned_regions"
    }

    pub fn cancellation_report(&self) -> Value {
        json!({
            "schema": "company_os.asupersync_cancellation_report.v1",
            "region_id": self.region_id,
            "cancelled": self.status == RegionStatus::Cancelled,
            "new_steps_refused_after_cancel": self.status == RegionStatus::Cancelled,
            "event_count": self.events.len(),
            "scope": "in_memory_capability_probe",
            "owned_child_cleanup": false,
            "production_cancellation_drain_supported": false,
        })
    }

    pub fn runtime_promotion_report(&self) -> Value {
        json!({
            "schema": "company_os.asupersync_runtime_promotion.v1",
            "default_executor": self.runtime_name(),
            "default_runtime_status": "compatibility_probe",
            "capability_probe": true,
            "worker_dispatch_wired": false,
            "durable_regions": false,
            "owned_child_cleanup": false,
            "owned_region_runtime": false,
            "cancellation_replay_supported": false,
            "asupersync_feature_linked": Self::asupersync_feature_linked(),
            "asupersync_promoted_to_default_executor": false,
            "stable_owned_region_default": false,
            "upstream_feature_required_for_crate_default": "asupersync-runtime",
            "probe_tests": "implemented_in_src/company_os/asupersync_region.rs",
            "note": "feature linkage is visible but does not promote this in-memory probe to production execution",
        })
    }

    pub fn event_count(&self) -> usize {
        self.events.len()
    }

    pub fn status_label(&self) -> &'static str {
        match self.status {
            RegionStatus::Active => "active",
            RegionStatus::UpstreamLinked => "upstream_linked",
            RegionStatus::Cancelled => "cancelled",
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "region_id": self.region_id,
            "label": self.label,
            "status": self.status_label(),
            "default_runtime": self.runtime_name(),
            "default_runtime_status": "compatibility_probe",
            "capability_probe": true,
            "worker_dispatch_wired": false,
            "durable_regions": false,
            "owned_child_cleanup": false,
            "owned_region_runtime": false,
            "cancellation_replay_supported": false,
            "asupersync_dependency_declared": true,
            "asupersync_feature_enabled": cfg!(feature = "asupersync-runtime"),
            "asupersync_linked": cfg!(feature = "asupersync-runtime"),
            "asupersync_link_probe": asupersync_link_probe(),
            "asupersync_promoted_to_default_executor": false,
            "stable_owned_region_default": false,
            "runtime_promotion": self.runtime_promotion_report(),
            "cancellation_report": self.cancellation_report(),
            "replay": self.replay(),
            "asupersync_runtime_note": if cfg!(feature = "asupersync-runtime") {
                "feature includes the experimental coding-worker Cx cancellation/drain adapter; this in-memory probe does not imply default-runtime promotion"
            } else {
                "in-memory compatibility probe only; compile the optional feature before requesting the experimental coding-worker adapter"
            },
        })
    }

    pub fn cancel(&mut self) {
        if self.status != RegionStatus::Cancelled {
            self.record_event("cancel", "operator", json!({}));
        }
        self.status = RegionStatus::Cancelled;
    }
}

/// NIF: `open_region/1` → `ResourceArc<AsupersyncRegion>`
pub fn open_region(label: &str) -> AsupersyncRegion {
    AsupersyncRegion::open(label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owned_region_replay_is_deterministic() {
        let mut region = AsupersyncRegion::open("agentchat-run");
        region
            .record_step("route", json!({"task": "task://abc"}))
            .unwrap();
        region
            .record_step("tool", json!({"name": "company_create_task"}))
            .unwrap();

        let replay = region.replay();
        assert_eq!(replay["schema"], "company_os.asupersync_region_replay.v1");
        assert_eq!(replay["event_count"], 3);
        assert_eq!(replay["events"][0]["seq"], 0);
        assert_eq!(replay["events"][1]["seq"], 1);
        assert_eq!(replay["events"][2]["seq"], 2);
    }

    #[test]
    fn cancellation_refuses_new_steps_and_reports_lossless_state() {
        let mut region = AsupersyncRegion::open("agentchat-cancel");
        region.record_step("before", json!({"ok": true})).unwrap();
        region.cancel();

        let err = region
            .record_step("after", json!({"should": "fail"}))
            .unwrap_err();
        assert!(err.contains("region is cancelled"));
        assert_eq!(region.status, RegionStatus::Cancelled);
        assert_eq!(region.event_count(), 3);
        assert_eq!(region.cancellation_report()["cancelled"], true);
        assert_eq!(
            region.cancellation_report()["new_steps_refused_after_cancel"],
            true
        );
    }

    #[test]
    fn runtime_promotion_is_truthful_for_current_feature_gate() {
        let region = AsupersyncRegion::open("promotion");
        let report = region.runtime_promotion_report();
        assert_eq!(
            report["schema"],
            "company_os.asupersync_runtime_promotion.v1"
        );
        assert_eq!(report["default_executor"], "company_os_owned_regions");
        assert_eq!(report["default_runtime_status"], "compatibility_probe");
        assert_eq!(
            report["asupersync_feature_linked"],
            cfg!(feature = "asupersync-runtime")
        );
        assert_eq!(report["asupersync_promoted_to_default_executor"], false);
        assert_eq!(report["owned_region_runtime"], false);
        assert_eq!(region.to_json()["owned_region_runtime"], false);
    }

    #[test]
    fn cancelled_region_retains_compile_time_feature_linkage() {
        let mut region = AsupersyncRegion::open("cancelled-feature-link");
        region.cancel();

        assert_eq!(
            region.runtime_promotion_report()["asupersync_feature_linked"],
            cfg!(feature = "asupersync-runtime")
        );
    }
}
