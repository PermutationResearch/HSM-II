//! Replayable evidence emitted by executable-plan steps.
//!
//! Evidence rows point to content-addressed artifacts and settled receipts.
//! They do not contain model-authored rationales masquerading as proof.

use super::{validate_identifier, validate_sha256_digest, ExecutablePlanError};
use crate::canonical_input_digest;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use uuid::Uuid;

pub const PLAN_STEP_EVIDENCE_SCHEMA_V1: &str = "hsm.company_os.plan_step_evidence.v1";
pub const REPLAY_VERIFICATION_SCHEMA_V1: &str = "hsm.company_os.replay_verification.v1";
const MAX_EVIDENCE_ROWS: usize = 64;
const MAX_PREDICATE_NODES: usize = 256;
const MAX_EXPECTED_JSON_BYTES: usize = 256 * 1_024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanEvidenceArtifactKind {
    ToolResult,
    WorkspaceReceipt,
    FileSnapshot,
    PullRequestDiff,
    VerificationReport,
    BlobArtifact,
}

/// Stable artifact identity resolved by the host's tenant-scoped artifact
/// store. `content_digest` is verified against the fetched bytes during replay.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanEvidenceArtifactRef {
    pub kind: PlanEvidenceArtifactKind,
    pub artifact_id: String,
    pub content_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_type: Option<String>,
}

impl PlanEvidenceArtifactRef {
    fn validate(&self) -> Result<(), ExecutablePlanError> {
        validate_identifier("artifact.artifactId", &self.artifact_id)?;
        validate_sha256_digest("artifact.contentDigest", &self.content_digest)?;
        if self.media_type.as_ref().is_some_and(|media_type| {
            media_type.trim().is_empty()
                || media_type.len() > 256
                || media_type.chars().any(char::is_control)
        }) {
            return Err(invalid(
                "artifact.mediaType",
                "must be 1..=256 non-control characters when present",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PlanStepEffectRef {
    CompanyOp { op_id: Uuid },
    WorkspaceEffect { effect_id: Uuid },
    Control,
}

/// One append-only evidence row for one settled plan node and one artifact.
///
/// The executor creates this only after it has a durable artifact and, for an
/// effectful leaf, the corresponding settled receipt. `sequence` is assigned
/// by the authoritative task event log.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanStepEvidenceV1 {
    pub schema: String,
    pub evidence_id: Uuid,
    pub company_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<Uuid>,
    pub run_id: Uuid,
    pub plan_digest: String,
    pub input_digest: String,
    /// Deterministic occurrence identity for this node execution. A static
    /// `node_id` can occur more than once below `for_each`, so durable
    /// evidence and materialized effect identities bind the occurrence too.
    pub invocation_key: String,
    pub node_id: String,
    pub sequence: u64,
    pub effect: PlanStepEffectRef,
    pub artifact: PlanEvidenceArtifactRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_receipt_digest: Option<String>,
    pub evidence_digest: String,
}

impl PlanStepEvidenceV1 {
    pub fn seal(mut self) -> Result<Self, ExecutablePlanError> {
        self.evidence_digest = self.canonical_digest()?;
        self.validate()?;
        Ok(self)
    }

    pub fn validate(&self) -> Result<(), ExecutablePlanError> {
        if self.schema != PLAN_STEP_EVIDENCE_SCHEMA_V1 {
            return Err(invalid(
                "schema",
                format!("expected {PLAN_STEP_EVIDENCE_SCHEMA_V1}"),
            ));
        }
        if self.evidence_id.is_nil() || self.company_id.is_nil() || self.run_id.is_nil() {
            return Err(invalid(
                "identity",
                "evidence, company, and run ids must be non-nil UUIDs",
            ));
        }
        validate_sha256_digest("planDigest", &self.plan_digest)?;
        validate_sha256_digest("inputDigest", &self.input_digest)?;
        validate_identifier("invocationKey", &self.invocation_key)?;
        validate_identifier("nodeId", &self.node_id)?;
        if self.sequence == 0 {
            return Err(invalid("sequence", "must be greater than zero"));
        }
        match self.effect {
            PlanStepEffectRef::CompanyOp { op_id } if op_id.is_nil() => {
                return Err(invalid("effect.opId", "must be a non-nil UUID"));
            }
            PlanStepEffectRef::WorkspaceEffect { effect_id } if effect_id.is_nil() => {
                return Err(invalid("effect.effectId", "must be a non-nil UUID"));
            }
            PlanStepEffectRef::CompanyOp { .. } | PlanStepEffectRef::WorkspaceEffect { .. } => {
                let digest = self.settled_receipt_digest.as_deref().ok_or_else(|| {
                    invalid(
                        "settledReceiptDigest",
                        "effect evidence requires a settled receipt digest",
                    )
                })?;
                validate_sha256_digest("settledReceiptDigest", digest)?;
            }
            PlanStepEffectRef::Control => {
                if let Some(digest) = &self.settled_receipt_digest {
                    validate_sha256_digest("settledReceiptDigest", digest)?;
                }
            }
        }
        self.artifact.validate()?;
        let expected = self.canonical_digest()?;
        if self.evidence_digest != expected {
            return Err(invalid("evidenceDigest", format!("expected {expected}")));
        }
        Ok(())
    }

    pub fn canonical_digest(&self) -> Result<String, ExecutablePlanError> {
        let mut value = serde_json::to_value(self)
            .map_err(|error| ExecutablePlanError::Serialization(error.to_string()))?;
        if let Value::Object(object) = &mut value {
            object.remove("evidenceDigest");
        }
        Ok(canonical_input_digest(&value))
    }
}

/// Deterministic predicates a third party can replay from evidence rows and
/// artifact bytes without invoking a model.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum ReplayPredicate {
    ArtifactDigestEquals {
        evidence_id: Uuid,
        expected_digest: String,
    },
    ReceiptDigestEquals {
        evidence_id: Uuid,
        expected_digest: String,
    },
    JsonPointerEquals {
        evidence_id: Uuid,
        pointer: String,
        expected: Value,
    },
    All {
        predicates: Vec<ReplayPredicate>,
    },
}

/// Immutable evidence linkage suitable for a memory revision, skill candidate,
/// or policy-promotion candidate. Lifecycle state belongs to the governance
/// event log; this value answers only “what exact proof is replayed?”
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReplayVerificationV1 {
    pub schema: String,
    pub evidence_ids: Vec<Uuid>,
    pub predicate: ReplayPredicate,
    pub verification_digest: String,
}

impl ReplayVerificationV1 {
    pub fn seal(mut self) -> Result<Self, ExecutablePlanError> {
        self.evidence_ids.sort();
        self.evidence_ids.dedup();
        self.verification_digest = self.canonical_digest()?;
        self.validate()?;
        Ok(self)
    }

    pub fn validate(&self) -> Result<(), ExecutablePlanError> {
        if self.schema != REPLAY_VERIFICATION_SCHEMA_V1 {
            return Err(invalid(
                "schema",
                format!("expected {REPLAY_VERIFICATION_SCHEMA_V1}"),
            ));
        }
        if self.evidence_ids.is_empty() || self.evidence_ids.len() > MAX_EVIDENCE_ROWS {
            return Err(invalid(
                "evidenceIds",
                format!("must contain 1..={MAX_EVIDENCE_ROWS} ids"),
            ));
        }
        if self.evidence_ids.windows(2).any(|pair| pair[0] >= pair[1])
            || self.evidence_ids.iter().any(Uuid::is_nil)
        {
            return Err(invalid(
                "evidenceIds",
                "must contain unique non-nil ids in canonical order",
            ));
        }
        let mut referenced = BTreeSet::new();
        let mut predicate_count = 0;
        validate_predicate(&self.predicate, 0, &mut predicate_count, &mut referenced)?;
        let declared = self.evidence_ids.iter().copied().collect::<BTreeSet<_>>();
        if referenced != declared {
            return Err(invalid(
                "evidenceIds",
                "must exactly match the ids referenced by the predicate",
            ));
        }
        let expected = self.canonical_digest()?;
        if self.verification_digest != expected {
            return Err(invalid(
                "verificationDigest",
                format!("expected {expected}"),
            ));
        }
        Ok(())
    }

    pub fn canonical_digest(&self) -> Result<String, ExecutablePlanError> {
        let mut value = serde_json::to_value(self)
            .map_err(|error| ExecutablePlanError::Serialization(error.to_string()))?;
        if let Value::Object(object) = &mut value {
            object.remove("verificationDigest");
        }
        Ok(canonical_input_digest(&value))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplayVerificationLimits {
    pub max_artifact_bytes: usize,
    pub max_total_bytes: usize,
}

impl Default for ReplayVerificationLimits {
    fn default() -> Self {
        Self {
            max_artifact_bytes: 16 * 1_024 * 1_024,
            max_total_bytes: 64 * 1_024 * 1_024,
        }
    }
}

/// Artifact bytes and their authoritative evidence row, supplied by a
/// tenant-scoped artifact loader rather than by the candidate being verified.
pub struct ReplayEvidenceMaterial<'a> {
    pub evidence: &'a PlanStepEvidenceV1,
    pub artifact_bytes: &'a [u8],
}

/// Replays a verification predicate without a model.
///
/// All declared evidence rows are integrity-checked first, including hashing
/// the fetched artifact bytes. Predicate mismatches return `Ok(false)`;
/// malformed or incomplete replay input returns an error.
pub fn replay_verification(
    verification: &ReplayVerificationV1,
    evidence: &BTreeMap<Uuid, ReplayEvidenceMaterial<'_>>,
    limits: ReplayVerificationLimits,
) -> Result<bool, ExecutablePlanError> {
    verification.validate()?;
    if limits.max_artifact_bytes == 0 || limits.max_total_bytes == 0 {
        return Err(invalid(
            "replay.limits",
            "artifact and total byte limits must be greater than zero",
        ));
    }
    let declared = verification
        .evidence_ids
        .iter()
        .copied()
        .collect::<BTreeSet<_>>();
    let supplied = evidence.keys().copied().collect::<BTreeSet<_>>();
    if supplied != declared {
        return Err(invalid(
            "replay.evidence",
            "supplied evidence must exactly match the verification evidence ids",
        ));
    }

    let mut total_bytes = 0usize;
    for evidence_id in &verification.evidence_ids {
        let material = evidence.get(evidence_id).ok_or_else(|| {
            invalid(
                "replay.evidence",
                format!("evidence {evidence_id} was not supplied"),
            )
        })?;
        material.evidence.validate()?;
        if material.evidence.evidence_id != *evidence_id {
            return Err(invalid(
                "replay.evidence",
                "evidence map key does not match the row identity",
            ));
        }
        if material.artifact_bytes.len() > limits.max_artifact_bytes {
            return Err(invalid(
                "replay.artifactBytes",
                "artifact exceeds the per-artifact replay limit",
            ));
        }
        total_bytes = total_bytes
            .checked_add(material.artifact_bytes.len())
            .ok_or_else(|| invalid("replay.artifactBytes", "total byte count overflowed"))?;
        if total_bytes > limits.max_total_bytes {
            return Err(invalid(
                "replay.artifactBytes",
                "artifacts exceed the total replay limit",
            ));
        }
        if digest_bytes(material.artifact_bytes) != material.evidence.artifact.content_digest {
            return Ok(false);
        }
    }

    evaluate_predicate(&verification.predicate, evidence)
}

fn evaluate_predicate(
    predicate: &ReplayPredicate,
    evidence: &BTreeMap<Uuid, ReplayEvidenceMaterial<'_>>,
) -> Result<bool, ExecutablePlanError> {
    match predicate {
        ReplayPredicate::ArtifactDigestEquals {
            evidence_id,
            expected_digest,
        } => {
            let material = replay_material(evidence, *evidence_id)?;
            Ok(
                material.evidence.artifact.content_digest == *expected_digest
                    && digest_bytes(material.artifact_bytes) == *expected_digest,
            )
        }
        ReplayPredicate::ReceiptDigestEquals {
            evidence_id,
            expected_digest,
        } => Ok(replay_material(evidence, *evidence_id)?
            .evidence
            .settled_receipt_digest
            .as_deref()
            == Some(expected_digest.as_str())),
        ReplayPredicate::JsonPointerEquals {
            evidence_id,
            pointer,
            expected,
        } => {
            let material = replay_material(evidence, *evidence_id)?;
            let Ok(value) = serde_json::from_slice::<Value>(material.artifact_bytes) else {
                return Ok(false);
            };
            Ok(value.pointer(pointer) == Some(expected))
        }
        ReplayPredicate::All { predicates } => {
            for child in predicates {
                if !evaluate_predicate(child, evidence)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
    }
}

fn replay_material<'a>(
    evidence: &'a BTreeMap<Uuid, ReplayEvidenceMaterial<'a>>,
    evidence_id: Uuid,
) -> Result<&'a ReplayEvidenceMaterial<'a>, ExecutablePlanError> {
    evidence.get(&evidence_id).ok_or_else(|| {
        invalid(
            "replay.evidence",
            format!("evidence {evidence_id} was not supplied"),
        )
    })
}

fn digest_bytes(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

fn validate_predicate(
    predicate: &ReplayPredicate,
    depth: usize,
    node_count: &mut usize,
    referenced: &mut BTreeSet<Uuid>,
) -> Result<(), ExecutablePlanError> {
    if depth > 16 {
        return Err(invalid("predicate", "exceeds the depth limit"));
    }
    *node_count += 1;
    if *node_count > MAX_PREDICATE_NODES {
        return Err(invalid("predicate", "exceeds the node limit"));
    }
    match predicate {
        ReplayPredicate::ArtifactDigestEquals {
            evidence_id,
            expected_digest,
        }
        | ReplayPredicate::ReceiptDigestEquals {
            evidence_id,
            expected_digest,
        } => {
            if evidence_id.is_nil() {
                return Err(invalid("predicate.evidenceId", "must be a non-nil UUID"));
            }
            referenced.insert(*evidence_id);
            validate_sha256_digest("predicate.expectedDigest", expected_digest)?;
        }
        ReplayPredicate::JsonPointerEquals {
            evidence_id,
            pointer,
            expected,
        } => {
            if evidence_id.is_nil() {
                return Err(invalid("predicate.evidenceId", "must be a non-nil UUID"));
            }
            referenced.insert(*evidence_id);
            if !valid_json_pointer(pointer) {
                return Err(invalid(
                    "predicate.pointer",
                    "must be a bounded RFC 6901 JSON pointer",
                ));
            }
            if serde_json::to_vec(expected)
                .map_err(|error| ExecutablePlanError::Serialization(error.to_string()))?
                .len()
                > MAX_EXPECTED_JSON_BYTES
            {
                return Err(invalid(
                    "predicate.expected",
                    "exceeds the expected-value byte limit",
                ));
            }
        }
        ReplayPredicate::All { predicates } => {
            if predicates.is_empty() || predicates.len() > 16 {
                return Err(invalid(
                    "predicate.predicates",
                    "must contain 1..=16 predicates",
                ));
            }
            for child in predicates {
                validate_predicate(child, depth + 1, node_count, referenced)?;
            }
        }
    }
    Ok(())
}

fn valid_json_pointer(pointer: &str) -> bool {
    if pointer.len() > 1_024 || pointer.chars().any(char::is_control) {
        return false;
    }
    if pointer.is_empty() {
        return true;
    }
    if !pointer.starts_with('/') {
        return false;
    }
    let bytes = pointer.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'~' {
            if bytes
                .get(index + 1)
                .is_none_or(|next| !matches!(next, b'0' | b'1'))
            {
                return false;
            }
            index += 1;
        }
        index += 1;
    }
    true
}

fn invalid(field: impl Into<String>, reason: impl Into<String>) -> ExecutablePlanError {
    ExecutablePlanError::InvalidField {
        field: field.into(),
        reason: reason.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn digest(character: char) -> String {
        format!("sha256:{}", character.to_string().repeat(64))
    }

    #[test]
    fn effect_evidence_requires_a_settled_receipt_and_content_addressed_artifact() {
        let artifact_bytes = br#"{"status":"succeeded"}"#;
        let evidence = PlanStepEvidenceV1 {
            schema: PLAN_STEP_EVIDENCE_SCHEMA_V1.into(),
            evidence_id: Uuid::new_v4(),
            company_id: Uuid::new_v4(),
            task_id: Some(Uuid::new_v4()),
            run_id: Uuid::new_v4(),
            plan_digest: digest('a'),
            input_digest: digest('b'),
            node_id: "close-issue".into(),
            invocation_key: "root/for_each:close-stale:0/close-issue".into(),
            sequence: 7,
            effect: PlanStepEffectRef::CompanyOp {
                op_id: Uuid::new_v4(),
            },
            artifact: PlanEvidenceArtifactRef {
                kind: PlanEvidenceArtifactKind::ToolResult,
                artifact_id: "blob/result-7".into(),
                content_digest: digest_bytes(artifact_bytes),
                media_type: Some("application/json".into()),
            },
            settled_receipt_digest: Some(digest('d')),
            evidence_digest: String::new(),
        }
        .seal()
        .unwrap();

        evidence.validate().unwrap();

        let verification = ReplayVerificationV1 {
            schema: REPLAY_VERIFICATION_SCHEMA_V1.into(),
            evidence_ids: vec![evidence.evidence_id],
            predicate: ReplayPredicate::All {
                predicates: vec![
                    ReplayPredicate::ArtifactDigestEquals {
                        evidence_id: evidence.evidence_id,
                        expected_digest: evidence.artifact.content_digest.clone(),
                    },
                    ReplayPredicate::ReceiptDigestEquals {
                        evidence_id: evidence.evidence_id,
                        expected_digest: evidence.settled_receipt_digest.clone().unwrap(),
                    },
                    ReplayPredicate::JsonPointerEquals {
                        evidence_id: evidence.evidence_id,
                        pointer: "/status".into(),
                        expected: json!("succeeded"),
                    },
                ],
            },
            verification_digest: String::new(),
        }
        .seal()
        .unwrap();
        let material = BTreeMap::from([(
            evidence.evidence_id,
            ReplayEvidenceMaterial {
                evidence: &evidence,
                artifact_bytes,
            },
        )]);
        assert!(replay_verification(
            &verification,
            &material,
            ReplayVerificationLimits::default()
        )
        .unwrap());
    }

    #[test]
    fn replay_verification_ids_must_exactly_match_the_predicate() {
        let evidence_id = Uuid::new_v4();
        let verification = ReplayVerificationV1 {
            schema: REPLAY_VERIFICATION_SCHEMA_V1.into(),
            evidence_ids: vec![Uuid::new_v4(), evidence_id],
            predicate: ReplayPredicate::JsonPointerEquals {
                evidence_id,
                pointer: "/status".into(),
                expected: json!("succeeded"),
            },
            verification_digest: String::new(),
        };

        assert!(verification.seal().is_err());
    }

    #[test]
    fn replay_predicates_reject_noncanonical_digests_and_invalid_pointers() {
        let evidence_id = Uuid::new_v4();
        for predicate in [
            ReplayPredicate::ArtifactDigestEquals {
                evidence_id,
                expected_digest: format!("sha256:{}", "A".repeat(64)),
            },
            ReplayPredicate::JsonPointerEquals {
                evidence_id,
                pointer: "/bad~2escape".into(),
                expected: Value::Null,
            },
        ] {
            let verification = ReplayVerificationV1 {
                schema: REPLAY_VERIFICATION_SCHEMA_V1.into(),
                evidence_ids: vec![evidence_id],
                predicate,
                verification_digest: String::new(),
            };
            assert!(verification.seal().is_err());
        }
    }
}
