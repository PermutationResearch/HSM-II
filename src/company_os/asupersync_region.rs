//! asupersync region handle — future structured-concurrency substrate.
//!
//! NIF resource: `ResourceArc<AsupersyncRegion>` when Rustler path is enabled.
//! Today this is a gated adapter handle; Tokio remains the default runtime.
//! Enable the optional Cargo feature `asupersync-runtime` only for compile-gated
//! integration work until the upstream 0.x API and toolchain requirements settle.

use serde_json::{json, Value};
use uuid::Uuid;

#[cfg(feature = "asupersync-runtime")]
fn asupersync_link_probe() -> Value {
    json!({
        "crate": "asupersync",
        "budget_type": std::any::type_name::<asupersync::types::Budget>(),
        "outcome_type": std::any::type_name::<asupersync::types::Outcome<(), ()>>(),
        "region_id_type": std::any::type_name::<asupersync::types::RegionId>(),
        "try_trait_v2_source": "asupersync 0.3.4 crate attribute",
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
    /// Region opened but asupersync is not linked — adapter stub only.
    Stub,
    /// `HSM_ASUPERSYNC_RUNTIME=1` — experimental adapter requested.
    AdapterRequested,
    /// Optional asupersync crate is declared and the adapter feature is enabled,
    /// but Company OS has not promoted it to the default executor yet.
    LinkedAdapter,
    /// Future: real asupersync region owns tasks.
    Active,
    Cancelled,
}

/// Region handle for supervised workflow steps (NIF `open_region/1`).
#[derive(Debug, Clone)]
pub struct AsupersyncRegion {
    pub region_id: Uuid,
    pub label: String,
    pub status: RegionStatus,
}

impl AsupersyncRegion {
    pub fn open(label: impl Into<String>) -> Self {
        let requested = std::env::var("HSM_ASUPERSYNC_RUNTIME")
            .ok()
            .map(|s| matches!(s.trim(), "1" | "true" | "TRUE" | "yes" | "on"))
            .unwrap_or(false);
        Self {
            region_id: Uuid::new_v4(),
            label: label.into(),
            status: if cfg!(feature = "asupersync-runtime") && requested {
                RegionStatus::LinkedAdapter
            } else if requested {
                RegionStatus::AdapterRequested
            } else {
                RegionStatus::Stub
            },
        }
    }

    pub fn cancel(&mut self) {
        self.status = RegionStatus::Cancelled;
    }

    pub fn to_json(&self) -> Value {
        json!({
            "region_id": self.region_id,
            "label": self.label,
            "status": match self.status {
                RegionStatus::Stub => "stub",
                RegionStatus::AdapterRequested => "adapter_requested",
                RegionStatus::LinkedAdapter => "linked_adapter",
                RegionStatus::Active => "active",
                RegionStatus::Cancelled => "cancelled",
            },
            "default_runtime": "tokio",
            "asupersync_dependency_declared": true,
            "asupersync_feature_enabled": cfg!(feature = "asupersync-runtime"),
            "asupersync_linked": cfg!(feature = "asupersync-runtime"),
            "asupersync_link_probe": asupersync_link_probe(),
            "asupersync_promoted_to_default_executor": false,
            "asupersync_runtime_note": "optional dependency; active executor requires feature-gated compile and cancellation/replay tests",
        })
    }
}

/// NIF: `open_region/1` → `ResourceArc<AsupersyncRegion>`
pub fn open_region(label: &str) -> AsupersyncRegion {
    AsupersyncRegion::open(label)
}
