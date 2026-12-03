//! Deterministic outbound review batches and server-side connector contract.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::company_os::review_manifest::{DiffManifest, ValidatedReviewMap};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct OutboundFinding {
    pub finding_outcome_id: Uuid,
    pub annotation_id: Uuid,
    pub hunk_id: String,
    pub path: String,
    /// The authoritative diff side for these coordinates: `old` or `new`.
    pub side: String,
    pub start_line: u32,
    pub end_line: u32,
    pub summary: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ConnectorIdentity {
    pub connector_id: Uuid,
    pub account_id: Uuid,
    pub provider: String,
    pub config_digest: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DeliveryDestination {
    pub connector_key: String,
    pub account_ref: String,
    pub remote_subject: String,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct ReviewDeliveryPreview {
    pub schema: &'static str,
    pub review_artifact_id: Uuid,
    pub review_map_id: Uuid,
    pub patch_digest: String,
    pub map_digest: String,
    pub summary: String,
    pub findings: Vec<OutboundFinding>,
    pub destination: DeliveryDestination,
    pub connector: ConnectorIdentity,
    pub payload_digest: String,
    pub external_effect_requires_approval: bool,
    pub task_mutation_authority: bool,
}

pub fn build_delivery_preview(
    artifact_id: Uuid,
    review_map_id: Uuid,
    patch_digest: &str,
    map_digest: &str,
    manifest: &DiffManifest,
    review_map: &ValidatedReviewMap,
    summary: &str,
    findings: Vec<OutboundFinding>,
    destination: DeliveryDestination,
    connector: ConnectorIdentity,
) -> Result<ReviewDeliveryPreview, String> {
    digest("patch digest", patch_digest)?;
    digest("map digest", map_digest)?;
    bounded("delivery summary", summary, 8_192)?;
    bounded("connector key", &destination.connector_key, 128)?;
    bounded("account ref", &destination.account_ref, 256)?;
    bounded("remote subject", &destination.remote_subject, 512)?;
    bounded("connector provider", &connector.provider, 128)?;
    digest("connector config digest", &connector.config_digest)?;
    if findings.is_empty() || findings.len() > 100 {
        return Err("review delivery requires 1..=100 findings".into());
    }
    if manifest.patch_digest != patch_digest
        || review_map.review_artifact_id != artifact_id
        || review_map.patch_digest != patch_digest
        || review_map.manifest_digest != manifest.manifest_digest
    {
        return Err("review delivery map does not match the exact artifact patch".into());
    }
    let hunk_by_id = manifest
        .hunks
        .iter()
        .map(|hunk| (hunk.id.as_str(), hunk))
        .collect::<std::collections::BTreeMap<_, _>>();
    let file_by_id = manifest
        .files
        .iter()
        .map(|file| (file.id.as_str(), file))
        .collect::<std::collections::BTreeMap<_, _>>();
    let mut outcome_ids = BTreeSet::new();
    let mut annotation_ids = BTreeSet::new();
    let mut findings = findings;
    for finding in &findings {
        if !outcome_ids.insert(finding.finding_outcome_id)
            || !annotation_ids.insert(finding.annotation_id)
        {
            return Err(
                "review delivery findings must be deduplicated by outcome and annotation".into(),
            );
        }
        bounded("finding summary", &finding.summary, 4_096)?;
        if finding.start_line == 0 || finding.end_line < finding.start_line {
            return Err("review delivery finding line range is invalid".into());
        }
        let hunk = hunk_by_id
            .get(finding.hunk_id.as_str())
            .ok_or_else(|| "review delivery finding references an invented hunk".to_string())?;
        let file = file_by_id
            .get(hunk.file_id.as_str())
            .ok_or_else(|| "review delivery hunk references an invented file".to_string())?;
        if file.display_path != finding.path {
            return Err("review delivery finding path does not match its exact hunk".into());
        }
        if !matches!(finding.side.as_str(), "old" | "new") {
            return Err("review delivery finding side must be old or new".into());
        }
        let inside_old = hunk.old_count > 0
            && finding.start_line >= hunk.old_start
            && finding.end_line < hunk.old_start.saturating_add(hunk.old_count);
        let inside_new = hunk.new_count > 0
            && finding.start_line >= hunk.new_start
            && finding.end_line < hunk.new_start.saturating_add(hunk.new_count);
        if (finding.side == "old" && !inside_old) || (finding.side == "new" && !inside_new) {
            return Err("review delivery finding lines do not belong to its exact hunk".into());
        }
    }
    findings.sort_by(|left, right| {
        left.path
            .cmp(&right.path)
            .then(left.start_line.cmp(&right.start_line))
            .then(left.finding_outcome_id.cmp(&right.finding_outcome_id))
    });
    let mut payload = Sha256::new();
    let mut field = |value: &str| {
        payload.update(value.len().to_string().as_bytes());
        payload.update(b":");
        payload.update(value.as_bytes());
    };
    field("company-os.review-delivery-preview/v1");
    field(&artifact_id.to_string());
    field(&review_map_id.to_string());
    field(patch_digest);
    field(map_digest);
    field(summary);
    field(&findings.len().to_string());
    for finding in &findings {
        field(&finding.finding_outcome_id.to_string());
        field(&finding.annotation_id.to_string());
        field(&finding.hunk_id);
        field(&finding.path);
        field(&finding.side);
        field(&finding.start_line.to_string());
        field(&finding.end_line.to_string());
        field(&finding.summary);
    }
    field(&destination.connector_key);
    field(&destination.account_ref);
    field(&destination.remote_subject);
    field(&connector.connector_id.to_string());
    field(&connector.account_id.to_string());
    field(&connector.provider);
    field(&connector.config_digest);
    let payload_digest = format!("{:x}", payload.finalize());
    Ok(ReviewDeliveryPreview {
        schema: "company-os.review-delivery-preview/v1",
        review_artifact_id: artifact_id,
        review_map_id,
        patch_digest: patch_digest.into(),
        map_digest: map_digest.into(),
        summary: summary.into(),
        findings,
        destination,
        connector,
        payload_digest,
        external_effect_requires_approval: true,
        task_mutation_authority: false,
    })
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ConnectorDeliveryReceipt {
    pub provider: String,
    pub remote_id: String,
    pub acknowledged: bool,
    pub resolved: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ConnectorFindingResolution {
    pub finding_outcome_id: Uuid,
    pub acknowledged: bool,
    pub resolved: bool,
    pub resolution_ref: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ConnectorResolution {
    pub provider: String,
    pub config_digest: String,
    pub remote_id: String,
    pub acknowledged: bool,
    pub resolved: bool,
    pub resolution_ref: Option<String>,
    pub findings: Vec<ConnectorFindingResolution>,
}

#[allow(async_fn_in_trait)]
pub trait ReviewDeliveryConnector: Send {
    async fn deliver(
        &mut self,
        idempotency_key: &str,
        preview: &ReviewDeliveryPreview,
    ) -> Result<ConnectorDeliveryReceipt, String>;

    async fn synchronize(&mut self, remote_id: &str) -> Result<ConnectorResolution, String>;
}

fn bounded(label: &str, value: &str, max: usize) -> Result<(), String> {
    let value = value.trim();
    if value.is_empty() || value.len() > max || value.chars().any(char::is_control) {
        return Err(format!("{label} must be 1..={max} printable bytes"));
    }
    Ok(())
}

fn digest(label: &str, value: &str) -> Result<(), String> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(format!("{label} must be lowercase SHA-256 hex"));
    }
    Ok(())
}

#[cfg(test)]
#[path = "review_delivery/tests.rs"]
mod tests;
