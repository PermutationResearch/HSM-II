//! Typed, tenant-bound living-world repair coordination requests.
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldRepairEnrollment {
    pub workspace_id: String,
    pub ledger_path: String,
    pub observe: bool,
    pub publish: bool,
    pub unattended: bool,
    #[serde(default)]
    pub builder_agent_id: Option<Uuid>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldRepairPublicationBegin {
    pub workspace_id: String,
    pub ledger_path: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldRepairPublicationObservation {
    pub intent_id: Uuid,
    pub lease_id: Uuid,
    pub payload_sha256: String,
    pub external_ref: String,
    pub bead_id: Option<String>,
    pub status: String,
    pub error: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldRepairCandidate {
    pub version_id: Uuid,
    pub regression_index: usize,
}
