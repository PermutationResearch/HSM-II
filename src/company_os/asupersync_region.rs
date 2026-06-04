//! asupersync region handle — future structured-concurrency substrate.
//!
//! NIF resource: `ResourceArc<AsupersyncRegion>` when Rustler path is enabled.
//! Today this is a library-only placeholder; Tokio remains the default runtime.

use serde_json::{json, Value};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegionStatus {
    /// Region opened but asupersync is not linked — adapter stub only.
    Stub,
    /// `HSM_ASUPERSYNC_RUNTIME=1` — experimental adapter requested.
    AdapterRequested,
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
            status: if requested {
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
                RegionStatus::Active => "active",
                RegionStatus::Cancelled => "cancelled",
            },
            "default_runtime": "tokio",
            "asupersync_linked": false,
        })
    }
}

/// NIF: `open_region/1` → `ResourceArc<AsupersyncRegion>`
pub fn open_region(label: &str) -> AsupersyncRegion {
    AsupersyncRegion::open(label)
}
