use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct BeadEvidenceProjection {
    pub status: String,
    pub bead_id: Option<String>,
    pub snapshot_digest: Option<String>,
    pub captured_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
    pub source_revision: Option<String>,
    pub gate_summary: Option<Value>,
    pub capacity_summary: Option<Value>,
}

pub(in crate::company_os) fn valid_beads_source_revision(value: &str) -> bool {
    let Some(rest) = value.strip_prefix("beads-snapshot-sha256:") else {
        return false;
    };
    let Some((snapshot_digest, epoch_digest)) = rest.split_once(";epoch-sha256:") else {
        return false;
    };
    [snapshot_digest, epoch_digest].iter().all(|digest| {
        digest.len() == 64
            && digest
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    })
}
