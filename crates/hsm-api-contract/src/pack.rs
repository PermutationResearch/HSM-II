//! Portable Company OS pack contracts.
//!
//! A pack is a signed/versioned description of company operations: it can
//! declare the tasks, connectors, data scopes, policies, templates, and
//! approval requirements that it needs.  It never grants authority.  The
//! authenticated Company OS host resolves the active company and principal,
//! intersects requested scopes with host grants, and sends only the resulting
//! context to a model.
//!
//! This module is deliberately transport-neutral so the same manifest can be
//! used by the Rust runtime, the CLI, SDKs, and embeddable UI surfaces.

use crate::extension::canonical_input_digest;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub const PACK_MANIFEST_SCHEMA: &str = "hsm.company_os.pack_manifest.v1";
pub const PACK_KIND: &str = "company-os-pack";
pub const PACK_CONTEXT_BUNDLE_SCHEMA: &str = "hsm.company_os.context_bundle.v1";
pub const PACK_ACTION_PROPOSAL_SCHEMA: &str = "hsm.company_os.pack_action_proposal.v1";
pub const PACK_ACTION_GATEWAY_RESULT_SCHEMA: &str = "hsm.company_os.pack_action_gateway_result.v1";

const MAX_LIST_ITEMS: usize = 256;
const MAX_STRING_BYTES: usize = 4096;
const MAX_IDENTIFIER_BYTES: usize = 256;
const SHA256_HEX_LENGTH: usize = 64;

/// The risk vocabulary is descriptive.  It is an input to host policy, not
/// an authorization decision made by the pack.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackRiskLevel {
    #[default]
    Low,
    Medium,
    High,
    Critical,
}

/// Sensitivity ceiling supplied by the authenticated host when compiling a
/// context bundle.  A pack may request data scopes but cannot raise this
/// ceiling.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackSensitivity {
    Public,
    #[default]
    Internal,
    Confidential,
    Restricted,
}

/// Relative file references carried by a local or exported pack.  The
/// manifest only names files; loading, parsing, and authority remain host
/// responsibilities.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PackContentRefs {
    #[serde(default)]
    pub company_profile: Vec<String>,
    #[serde(default)]
    pub document_profiles: Vec<String>,
    #[serde(default)]
    pub workflows: Vec<String>,
    #[serde(default)]
    pub policies: Vec<String>,
    #[serde(default)]
    pub approval_rules: Vec<String>,
    #[serde(default)]
    pub templates: Vec<String>,
    #[serde(default)]
    pub automations: Vec<String>,
    #[serde(default)]
    pub onboarding: Vec<String>,
}

impl PackContentRefs {
    /// Return declared files in a stable category/path order.
    #[must_use]
    pub fn paths(&self) -> Vec<String> {
        let groups = [
            &self.company_profile,
            &self.document_profiles,
            &self.workflows,
            &self.policies,
            &self.approval_rules,
            &self.templates,
            &self.automations,
            &self.onboarding,
        ];
        let mut paths = groups
            .into_iter()
            .flat_map(|group| group.iter().cloned())
            .collect::<Vec<_>>();
        paths.sort();
        paths.dedup();
        paths
    }
}

/// Self-describing, portable Company OS pack manifest.
///
/// All fields are descriptive.  In particular, `requires` and `dataScopes`
/// are requests, not grants; `requiredApprovals` is a declaration consumed by
/// host policy; and `connectors`/`requires` contain identifiers rather than
/// credentials or endpoints.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PackManifest {
    pub schema: String,
    pub kind: String,
    pub id: String,
    pub version: String,
    pub publisher: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub company_ids: Vec<String>,
    #[serde(default)]
    pub industries: Vec<String>,
    #[serde(default)]
    pub roles: Vec<String>,
    #[serde(default)]
    pub locales: Vec<String>,
    #[serde(default)]
    pub provides: Vec<String>,
    #[serde(default)]
    pub supported_tasks: Vec<String>,
    #[serde(default)]
    pub required_approvals: Vec<String>,
    /// Connector identifiers requested by this pack.  This field never
    /// carries endpoints, API keys, or secret references.
    #[serde(default)]
    pub connectors: Vec<String>,
    /// Other host-resolved requirements declared by this pack.  In v1 these
    /// are opaque identifiers; they still cannot carry credentials or grant
    /// authority.
    #[serde(default)]
    pub requires: Vec<String>,
    #[serde(default)]
    pub data_scopes: Vec<String>,
    #[serde(default)]
    pub risk_levels: BTreeMap<String, PackRiskLevel>,
    #[serde(default)]
    pub conflicts_with: Vec<String>,
    pub compatible_company_os: String,
    #[serde(default)]
    pub tests: Vec<String>,
    #[serde(default)]
    pub retention: BTreeMap<String, String>,
    #[serde(default)]
    pub content: PackContentRefs,
    /// Optional content address supplied by a registry.  It is calculated
    /// over the canonical manifest with this field omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
}

impl PackManifest {
    /// Validate the portable contract and every descriptive declaration.
    ///
    /// Unknown fields are rejected by Serde before this method runs.  That is
    /// intentional: fields such as `permissions`, `grants`, `token`, or
    /// `credentials` must not silently become part of a pack authority model.
    pub fn validate(&self) -> Result<(), PackManifestError> {
        if self.schema != PACK_MANIFEST_SCHEMA {
            return Err(invalid(
                "schema",
                format!("expected {PACK_MANIFEST_SCHEMA}"),
            ));
        }
        if self.kind != PACK_KIND {
            return Err(invalid("kind", format!("expected {PACK_KIND}")));
        }
        validate_identifier("id", &self.id)?;
        validate_semver("version", &self.version)?;
        validate_text("publisher", &self.publisher, MAX_IDENTIFIER_BYTES)?;
        validate_text("name", &self.name, MAX_STRING_BYTES)?;
        if let Some(description) = self.description.as_deref() {
            validate_text("description", description, MAX_STRING_BYTES)?;
        }
        validate_identifier_list("companyIds", &self.company_ids)?;
        validate_identifier_list("industries", &self.industries)?;
        validate_identifier_list("roles", &self.roles)?;
        validate_identifier_list("locales", &self.locales)?;
        validate_identifier_list("provides", &self.provides)?;
        if self.supported_tasks.is_empty() {
            return Err(invalid(
                "supportedTasks",
                "must contain at least one task identifier",
            ));
        }
        validate_identifier_list("supportedTasks", &self.supported_tasks)?;
        validate_identifier_list("requiredApprovals", &self.required_approvals)?;
        validate_identifier_list("connectors", &self.connectors)?;
        validate_identifier_list("requires", &self.requires)?;
        validate_identifier_list("dataScopes", &self.data_scopes)?;
        validate_identifier_list("conflictsWith", &self.conflicts_with)?;
        validate_identifier_list("tests", &self.tests)?;
        validate_compatibility_constraint(&self.compatible_company_os)?;

        if contains_identifier(&self.conflicts_with, &self.id) {
            return Err(invalid(
                "conflictsWith",
                "may not contain the pack's own id",
            ));
        }

        if self.risk_levels.len() > MAX_LIST_ITEMS {
            return Err(invalid(
                "riskLevels",
                format!("must contain at most {MAX_LIST_ITEMS} entries"),
            ));
        }
        for task in self.risk_levels.keys() {
            validate_identifier("riskLevels", task)?;
            if !contains_identifier(&self.supported_tasks, task) {
                return Err(invalid(
                    "riskLevels",
                    format!("task '{task}' is not listed in supportedTasks"),
                ));
            }
        }

        if self.retention.len() > MAX_LIST_ITEMS {
            return Err(invalid(
                "retention",
                format!("must contain at most {MAX_LIST_ITEMS} entries"),
            ));
        }
        for (key, value) in &self.retention {
            validate_identifier("retention", key)?;
            validate_text("retention", value, 128)?;
        }
        for path in self.content.paths() {
            validate_relative_path("content", &path)?;
        }
        if let Some(digest) = self.digest.as_deref() {
            validate_sha256("digest", digest)?;
            let expected = self.canonical_digest()?;
            if digest != expected {
                return Err(PackManifestError::DigestMismatch {
                    expected,
                    actual: digest.to_owned(),
                });
            }
        }
        Ok(())
    }

    /// Compute a stable SHA-256 digest independent of JSON object key order.
    /// The optional `digest` field is excluded to avoid a self-referential
    /// hash.
    pub fn canonical_digest(&self) -> Result<String, PackManifestError> {
        let mut value = serde_json::to_value(self).map_err(|error| {
            PackManifestError::Serialization(format!("serialize manifest: {error}"))
        })?;
        if let Value::Object(object) = &mut value {
            object.remove("digest");
        }
        Ok(canonical_input_digest(&value))
    }

    /// The declared risk for a task.  Undeclared task risk is intentionally
    /// conservative and resolves to `medium` for host policy inspection.
    #[must_use]
    pub fn risk_level_for(&self, task: &str) -> PackRiskLevel {
        self.risk_levels
            .iter()
            .find(|(declared, _)| declared.eq_ignore_ascii_case(task))
            .map_or(PackRiskLevel::Medium, |(_, level)| *level)
    }

    /// Stable identity used by registry and resolver logs.
    #[must_use]
    pub fn identity(&self) -> String {
        format!("{}@{}", self.id, self.version)
    }
}

/// Provenance for a policy that the authenticated host applied while
/// compiling a context bundle.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PackPolicyRef {
    pub id: String,
    pub digest: String,
}

/// A source reference in a governed context bundle.  The source body is not
/// carried here; only the bounded metadata needed for evidence and budgeting
/// is exposed to downstream providers.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PackSourceRef {
    pub kind: String,
    pub id: String,
    pub digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
}

/// Context section accounting intentionally mirrors the existing
/// `ContextManifest` vocabulary so the Company OS ledger can record the same
/// included/omitted/truncated decisions at the runtime boundary.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PackContextSection {
    pub id: String,
    pub source: PackSourceRef,
    pub included: bool,
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub omission_reason: Option<String>,
}

/// Host-owned context budget and sensitivity ceiling.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PackContextLimits {
    pub max_bytes: u64,
    pub max_tokens: u64,
    pub sensitivity: PackSensitivity,
}

/// Pack identity and scope accounting selected for one task.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PackResolvedPack {
    pub id: String,
    pub version: String,
    pub digest: String,
    pub score: i64,
    pub match_reasons: Vec<String>,
    pub requested_data_scopes: Vec<String>,
    pub granted_data_scopes: Vec<String>,
}

/// The governed artifact sent to an AI provider after deterministic pack
/// resolution.  It carries evidence and limits, not raw company memory or
/// execution authority.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PackContextBundle {
    pub schema: String,
    pub company_id: String,
    pub principal_id: String,
    pub task: String,
    pub locale: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    pub packs: Vec<PackResolvedPack>,
    pub policies: Vec<PackPolicyRef>,
    pub requested_data_scopes: Vec<String>,
    pub granted_data_scopes: Vec<String>,
    /// Host-derived permissions actually used to compile this bundle.  A
    /// pack declaration never appears here unless the host supplied it.
    pub permissions_used: Vec<String>,
    /// Pack manifests, policy records, and source references that contributed
    /// to this bundle.  Bodies remain outside the bundle and are addressed by
    /// digest for later ledger verification.
    pub provenance: Vec<PackSourceRef>,
    pub sections: Vec<PackContextSection>,
    pub missing_information: Vec<String>,
    pub expires_at: chrono::DateTime<chrono::Utc>,
    pub limits: PackContextLimits,
    pub digest: String,
}

/// Proposed action envelope for the existing Company OS action/effect and
/// approval gateway.  This is a proposal only; it cannot be executed by a
/// pack, provider, model, or embedded UI.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PackActionProposal {
    pub schema: String,
    pub company_id: String,
    pub principal_id: String,
    pub task: String,
    pub pack_id: String,
    pub pack_version: String,
    pub action: String,
    pub effect: crate::extension::EffectClass,
    pub input_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required_approval: Option<String>,
}

/// Host-produced result shape for the existing policy/approval gateway.  The
/// pack contract exposes the envelope so SDKs can render it, but the host is
/// the only authority allowed to produce an executable allow result.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PackActionGatewayResult {
    pub schema: String,
    pub proposal_digest: String,
    pub decision: crate::extension_policy::EffectivePolicyDecision,
    #[serde(default)]
    pub reason_codes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_id: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PackManifestError {
    InvalidField { field: String, reason: String },
    DuplicateValue { field: String, value: String },
    DigestMismatch { expected: String, actual: String },
    Serialization(String),
}

impl std::fmt::Display for PackManifestError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidField { field, reason } => write!(formatter, "{field}: {reason}"),
            Self::DuplicateValue { field, value } => {
                write!(formatter, "{field}: duplicate value '{value}'")
            }
            Self::DigestMismatch { expected, actual } => write!(
                formatter,
                "digest does not match canonical manifest (expected {expected}, got {actual})"
            ),
            Self::Serialization(reason) => write!(formatter, "serialization: {reason}"),
        }
    }
}

impl std::error::Error for PackManifestError {}

fn invalid(field: impl Into<String>, reason: impl Into<String>) -> PackManifestError {
    PackManifestError::InvalidField {
        field: field.into(),
        reason: reason.into(),
    }
}

fn validate_text(
    field: &'static str,
    value: &str,
    max_bytes: usize,
) -> Result<(), PackManifestError> {
    if value.trim().is_empty() {
        return Err(invalid(field, "must not be empty"));
    }
    if value.len() > max_bytes {
        return Err(invalid(
            field,
            format!("must contain at most {max_bytes} UTF-8 bytes"),
        ));
    }
    if value.chars().any(char::is_control) {
        return Err(invalid(field, "must not contain control characters"));
    }
    Ok(())
}

fn validate_identifier(field: &'static str, value: &str) -> Result<(), PackManifestError> {
    if value.is_empty() || value.len() > MAX_IDENTIFIER_BYTES {
        return Err(invalid(
            field,
            format!("must contain 1..={MAX_IDENTIFIER_BYTES} bytes"),
        ));
    }
    if !value
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
    {
        return Err(invalid(field, "must start with an ASCII letter or digit"));
    }
    if !value.bytes().all(|byte| {
        byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b':' | b'/')
    }) {
        return Err(invalid(field, "contains unsupported identifier characters"));
    }
    Ok(())
}

fn validate_identifier_list(
    field: &'static str,
    values: &[String],
) -> Result<(), PackManifestError> {
    if values.len() > MAX_LIST_ITEMS {
        return Err(invalid(
            field,
            format!("must contain at most {MAX_LIST_ITEMS} items"),
        ));
    }
    let mut seen = BTreeSet::new();
    for value in values {
        validate_identifier(field, value)?;
        let normalized = value.to_ascii_lowercase();
        if !seen.insert(normalized) {
            return Err(PackManifestError::DuplicateValue {
                field: field.into(),
                value: value.clone(),
            });
        }
    }
    Ok(())
}

fn contains_identifier(values: &[String], candidate: &str) -> bool {
    values
        .iter()
        .any(|value| value.eq_ignore_ascii_case(candidate))
}

fn validate_semver(field: &'static str, value: &str) -> Result<(), PackManifestError> {
    let core = value.split('+').next().unwrap_or(value);
    let core = core.split('-').next().unwrap_or(core);
    let parts = core.split('.').collect::<Vec<_>>();
    if parts.len() != 3
        || parts.iter().any(|part| {
            part.is_empty()
                || part.len() > 10
                || !part.bytes().all(|byte| byte.is_ascii_digit())
                || (part.len() > 1 && part.starts_with('0'))
        })
    {
        return Err(invalid(
            field,
            "must use major.minor.patch semantic versioning",
        ));
    }
    validate_text(field, value, MAX_IDENTIFIER_BYTES)
}

fn validate_compatibility_constraint(value: &str) -> Result<(), PackManifestError> {
    let value = value.trim();
    let (prefix, required) = if let Some(required) = value.strip_prefix(">=") {
        (Some(">="), required)
    } else if let Some(required) = value.strip_prefix('^') {
        (Some("^"), required)
    } else if let Some(required) = value.strip_prefix('~') {
        (Some("~"), required)
    } else if let Some(required) = value.strip_prefix('=') {
        (Some("="), required)
    } else {
        (None, value)
    };
    if prefix.is_some_and(|_| required.trim_start() != required) {
        return Err(invalid(
            "compatibleCompanyOs",
            "must not contain whitespace after its range operator",
        ));
    }
    validate_semver("compatibleCompanyOs", required)
}

fn validate_relative_path(field: &'static str, value: &str) -> Result<(), PackManifestError> {
    if value.is_empty()
        || value.len() > MAX_IDENTIFIER_BYTES
        || value.starts_with('/')
        || value.contains('\\')
        || value
            .split('/')
            .any(|segment| segment.is_empty() || segment == "." || segment == "..")
    {
        return Err(invalid(
            field,
            "must be a bounded relative path without '.', '..', '\\', or empty segments",
        ));
    }
    if value.chars().any(char::is_control) {
        return Err(invalid(field, "must not contain control characters"));
    }
    Ok(())
}

fn validate_sha256(field: &'static str, value: &str) -> Result<(), PackManifestError> {
    let Some(hex) = value.strip_prefix("sha256:") else {
        return Err(invalid(field, "must use sha256:<64 hex characters> format"));
    };
    if hex.len() != SHA256_HEX_LENGTH || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(invalid(field, "must use sha256:<64 hex characters> format"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn manifest() -> PackManifest {
        PackManifest {
            schema: PACK_MANIFEST_SCHEMA.into(),
            kind: PACK_KIND.into(),
            id: "acme.operations".into(),
            version: "1.2.3".into(),
            publisher: "acme".into(),
            name: "Acme Operations".into(),
            description: Some("A portable operating pack".into()),
            company_ids: Vec::new(),
            industries: vec!["professional-services".into()],
            roles: vec!["operator".into()],
            locales: vec!["en-CA".into()],
            provides: vec!["workflows".into(), "policies".into()],
            supported_tasks: vec!["prepare_report".into()],
            required_approvals: vec!["external_communication".into()],
            requires: vec!["document-storage".into()],
            connectors: vec!["document-storage".into()],
            data_scopes: vec!["company.profile".into()],
            risk_levels: BTreeMap::from([("prepare_report".into(), PackRiskLevel::Medium)]),
            conflicts_with: Vec::new(),
            compatible_company_os: ">=1.0.0".into(),
            tests: vec!["tests/report.json".into()],
            retention: BTreeMap::from([("report_records".into(), "7y".into())]),
            content: PackContentRefs::default(),
            digest: None,
        }
    }

    #[test]
    fn manifest_round_trips_and_hashes_independently_of_object_key_order() {
        let first = serde_json::to_value(manifest()).expect("serialize manifest");
        let second = json!({
            "content": {},
            "retention": {"report_records": "7y"},
            "compatibleCompanyOs": ">=1.0.0",
            "conflictsWith": [],
            "riskLevels": {"prepare_report": "medium"},
            "dataScopes": ["company.profile"],
            "requires": ["document-storage"],
            "requiredApprovals": ["external_communication"],
            "connectors": ["document-storage"],
            "supportedTasks": ["prepare_report"],
            "provides": ["workflows", "policies"],
            "locales": ["en-CA"],
            "roles": ["operator"],
            "industries": ["professional-services"],
            "companyIds": [],
            "description": "A portable operating pack",
            "name": "Acme Operations",
            "publisher": "acme",
            "version": "1.2.3",
            "id": "acme.operations",
            "kind": PACK_KIND,
            "schema": PACK_MANIFEST_SCHEMA,
            "tests": ["tests/report.json"]
        });
        let first_manifest: PackManifest = serde_json::from_value(first).expect("decode first");
        let second_manifest: PackManifest = serde_json::from_value(second).expect("decode second");

        first_manifest.validate().expect("first manifest valid");
        second_manifest.validate().expect("second manifest valid");
        assert_eq!(
            first_manifest.canonical_digest().expect("first digest"),
            second_manifest.canonical_digest().expect("second digest")
        );
    }

    #[test]
    fn supplied_digest_must_match_the_canonical_manifest() {
        let mut value = manifest();
        value.digest = Some(value.canonical_digest().expect("compute digest"));
        value.validate().expect("matching digest valid");
        value.digest = Some(format!("sha256:{}", "0".repeat(SHA256_HEX_LENGTH)));
        assert!(matches!(
            value.validate(),
            Err(PackManifestError::DigestMismatch { .. })
        ));
    }

    #[test]
    fn unknown_authority_or_secret_fields_are_rejected_before_validation() {
        let mut value = serde_json::to_value(manifest()).expect("serialize manifest");
        value["permissions"] = json!({"companyScopes": ["company.*"]});
        value["apiKey"] = json!("must-not-be-here");
        let error = serde_json::from_value::<PackManifest>(value).expect_err("unknown fields");
        let message = error.to_string();
        assert!(
            message.contains("unknown field"),
            "unexpected error: {message}"
        );
    }

    #[test]
    fn content_paths_cannot_escape_the_pack() {
        let mut value = manifest();
        value.content.workflows = vec!["../private.json".into()];
        let error = value.validate().expect_err("path traversal must fail");
        assert!(error.to_string().contains("relative path"));
    }

    #[test]
    fn compatibility_constraint_accepts_supported_ranges_and_rejects_ambiguous_syntax() {
        for constraint in [">=1.0.0", "^1.2.3", "~1.2.3", "=1.2.3", "1.2.3"] {
            let mut value = manifest();
            value.compatible_company_os = constraint.into();
            value
                .validate()
                .expect("supported compatibility constraint");
        }

        for constraint in [">1.0.0", "1.x", "*", ">= 1.0.0"] {
            let mut value = manifest();
            value.compatible_company_os = constraint.into();
            assert!(value.validate().is_err(), "constraint should be rejected");
        }
    }
}
