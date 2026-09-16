//! Deterministic semantic-capability provider resolution.
//!
//! This module is a host-owned decision contract, not an extension-supplied
//! admission surface. Company OS projects current registry, tenant policy,
//! health, residency, cost, and quality facts into candidates. Hard gates run
//! before ranking, and every rejection is retained for receipts and operator
//! explanation.

use std::cmp::Reverse;
use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::extension::{EffectClass, ExtensionFeatureSet, ExtensionResourceScope};

pub const EXTENSION_PROVIDER_RESOLUTION_SCHEMA: &str = "hsm.extension.provider_resolution.v1";
pub const MAX_JSON_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderResolutionRequest {
    pub schema: String,
    pub company_id: Uuid,
    pub capability: String,
    pub effect: EffectClass,
    pub resource: ExtensionResourceScope,
    pub resolved_at: DateTime<Utc>,
    pub policy_digest: String,
    pub constraints: ProviderConstraints,
    #[serde(default)]
    pub candidates: Vec<ExtensionProviderCandidate>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderConstraints {
    /// Explicit allow-list. An empty list is invalid rather than ambient
    /// worldwide authority.
    pub allowed_residencies: Vec<String>,
    /// Explicitly accepted health states, normally only `healthy`.
    pub accepted_health: Vec<ProviderHealthStatus>,
    pub max_health_age_seconds: u32,
    #[serde(default)]
    pub required_features: Vec<ProviderFeature>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_estimated_cost_microunits: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimum_quality_millis: Option<u16>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionProviderCandidate {
    pub extension_id: String,
    pub extension_version: String,
    pub admission_status: ProviderAdmissionStatus,
    pub tenant_enabled: bool,
    #[serde(default)]
    pub policy_denials: Vec<String>,
    pub capability: String,
    pub effect: EffectClass,
    #[serde(default)]
    pub resources: Vec<ExtensionResourceScope>,
    pub residency: String,
    pub health_status: ProviderHealthStatus,
    pub health_observed_at: DateTime<Utc>,
    pub features: ExtensionFeatureSet,
    /// Lower values are preferred. This is an operator/tenant policy input,
    /// not a provider-controlled self-ranking score.
    pub tenant_preference_rank: u32,
    /// Fixed-point 0..=1000 quality projection. Floats are excluded so replay
    /// is identical across languages and architectures.
    pub quality_millis: u16,
    pub estimated_cost_microunits: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderAdmissionStatus {
    Staged,
    Reviewed,
    Trusted,
    Quarantined,
    Disabled,
    Revoked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderHealthStatus {
    Healthy,
    Degraded,
    Unhealthy,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderFeature {
    Streaming,
    Cancellation,
    Resumability,
    DryRun,
    Idempotency,
    ArtifactUpload,
    PrepareCommitVerify,
}

impl ProviderFeature {
    #[must_use]
    pub const fn is_supported_by(self, features: &ExtensionFeatureSet) -> bool {
        match self {
            Self::Streaming => features.streaming,
            Self::Cancellation => features.cancellation,
            Self::Resumability => features.resumability,
            Self::DryRun => features.dry_run,
            Self::Idempotency => features.idempotency,
            Self::ArtifactUpload => features.artifact_upload,
            Self::PrepareCommitVerify => features.prepare_commit_verify,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Streaming => "streaming",
            Self::Cancellation => "cancellation",
            Self::Resumability => "resumability",
            Self::DryRun => "dry_run",
            Self::Idempotency => "idempotency",
            Self::ArtifactUpload => "artifact_upload",
            Self::PrepareCommitVerify => "prepare_commit_verify",
        }
    }
}

impl ProviderAdmissionStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Staged => "staged",
            Self::Reviewed => "reviewed",
            Self::Trusted => "trusted",
            Self::Quarantined => "quarantined",
            Self::Disabled => "disabled",
            Self::Revoked => "revoked",
        }
    }
}

impl ProviderHealthStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Healthy => "healthy",
            Self::Degraded => "degraded",
            Self::Unhealthy => "unhealthy",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderResolutionStatus {
    Selected,
    NoEligibleProvider,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderRejectionCode {
    AdmissionNotTrusted,
    TenantDisabled,
    PolicyDenied,
    CapabilityMismatch,
    EffectMismatch,
    ResourceNotPermitted,
    HealthObservationInFuture,
    HealthStale,
    HealthUnacceptable,
    ResidencyDenied,
    RequiredFeatureMissing,
    CostCeilingExceeded,
    QualityFloorNotMet,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderRejection {
    pub code: ProviderRejectionCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderRank {
    pub tenant_preference_rank: u32,
    pub quality_millis: u16,
    pub estimated_cost_microunits: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderConsideration {
    pub extension_id: String,
    pub extension_version: String,
    pub eligible: bool,
    pub selected: bool,
    pub rank: ProviderRank,
    #[serde(default)]
    pub rejections: Vec<ProviderRejection>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSelection {
    pub extension_id: String,
    pub extension_version: String,
    pub rank: ProviderRank,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderResolution {
    pub schema: String,
    pub company_id: Uuid,
    pub capability: String,
    pub effect: EffectClass,
    pub resource: ExtensionResourceScope,
    pub resolved_at: DateTime<Utc>,
    pub policy_digest: String,
    pub status: ProviderResolutionStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected: Option<ProviderSelection>,
    pub considered: Vec<ProviderConsideration>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProviderResolutionError {
    InvalidField {
        field: &'static str,
        reason: String,
    },
    DuplicateCandidate {
        extension_id: String,
        extension_version: String,
    },
}

impl std::fmt::Display for ProviderResolutionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidField { field, reason } => write!(formatter, "{field}: {reason}"),
            Self::DuplicateCandidate {
                extension_id,
                extension_version,
            } => write!(
                formatter,
                "duplicate provider candidate '{extension_id}@{extension_version}'"
            ),
        }
    }
}

impl std::error::Error for ProviderResolutionError {}

impl ProviderResolutionRequest {
    pub fn validate(&self) -> Result<(), ProviderResolutionError> {
        if self.schema != EXTENSION_PROVIDER_RESOLUTION_SCHEMA {
            return invalid(
                "schema",
                format!("expected {EXTENSION_PROVIDER_RESOLUTION_SCHEMA}"),
            );
        }
        validate_identifier("capability", &self.capability)?;
        self.resource
            .validate()
            .map_err(|error| ProviderResolutionError::InvalidField {
                field: "resource",
                reason: error.to_string(),
            })?;
        if !is_sha256_digest(&self.policy_digest) {
            return invalid("policyDigest", "must use sha256:<64 hex> format");
        }
        self.constraints.validate()?;

        let mut seen = BTreeSet::new();
        for candidate in &self.candidates {
            candidate.validate()?;
            let identity = (
                candidate.extension_id.to_ascii_lowercase(),
                candidate.extension_version.clone(),
            );
            if !seen.insert(identity) {
                return Err(ProviderResolutionError::DuplicateCandidate {
                    extension_id: candidate.extension_id.clone(),
                    extension_version: candidate.extension_version.clone(),
                });
            }
        }
        Ok(())
    }
}

impl ProviderConstraints {
    pub fn validate(&self) -> Result<(), ProviderResolutionError> {
        if self.allowed_residencies.is_empty() {
            return invalid(
                "constraints.allowedResidencies",
                "must contain an explicit residency allow-list",
            );
        }
        validate_unique_identifiers("constraints.allowedResidencies", &self.allowed_residencies)?;
        if self.accepted_health.is_empty() {
            return invalid(
                "constraints.acceptedHealth",
                "must contain at least one accepted health state",
            );
        }
        if has_duplicates(&self.accepted_health) {
            return invalid("constraints.acceptedHealth", "must not contain duplicates");
        }
        if self.max_health_age_seconds == 0 || self.max_health_age_seconds > 86_400 {
            return invalid("constraints.maxHealthAgeSeconds", "must be in 1..=86400");
        }
        if has_duplicates(&self.required_features) {
            return invalid(
                "constraints.requiredFeatures",
                "must not contain duplicates",
            );
        }
        if self
            .minimum_quality_millis
            .is_some_and(|quality| quality > 1000)
        {
            return invalid("constraints.minimumQualityMillis", "must be in 0..=1000");
        }
        if self
            .max_estimated_cost_microunits
            .is_some_and(|cost| cost > MAX_JSON_SAFE_INTEGER)
        {
            return invalid(
                "constraints.maxEstimatedCostMicrounits",
                "must be exactly representable as a JSON integer",
            );
        }
        Ok(())
    }
}

impl ExtensionProviderCandidate {
    pub fn validate(&self) -> Result<(), ProviderResolutionError> {
        validate_identifier("candidates[].extensionId", &self.extension_id)?;
        validate_bounded_non_empty("candidates[].extensionVersion", &self.extension_version)?;
        validate_identifier("candidates[].capability", &self.capability)?;
        validate_identifier("candidates[].residency", &self.residency)?;
        validate_unique_identifiers("candidates[].policyDenials", &self.policy_denials)?;
        if self.quality_millis > 1000 {
            return invalid("candidates[].qualityMillis", "must be in 0..=1000");
        }
        if self.estimated_cost_microunits > MAX_JSON_SAFE_INTEGER {
            return invalid(
                "candidates[].estimatedCostMicrounits",
                "must be exactly representable as a JSON integer",
            );
        }
        for (index, resource) in self.resources.iter().enumerate() {
            resource
                .validate()
                .map_err(|error| ProviderResolutionError::InvalidField {
                    field: "candidates[].resources",
                    reason: error.to_string(),
                })?;
            if self.resources[..index].contains(resource) {
                return invalid(
                    "candidates[].resources",
                    "must not contain duplicate resource scopes",
                );
            }
        }
        Ok(())
    }

    fn rank(&self) -> ProviderRank {
        ProviderRank {
            tenant_preference_rank: self.tenant_preference_rank,
            quality_millis: self.quality_millis,
            estimated_cost_microunits: self.estimated_cost_microunits,
        }
    }
}

impl ProviderResolution {
    pub fn validate(&self) -> Result<(), ProviderResolutionError> {
        if self.schema != EXTENSION_PROVIDER_RESOLUTION_SCHEMA {
            return invalid(
                "schema",
                format!("expected {EXTENSION_PROVIDER_RESOLUTION_SCHEMA}"),
            );
        }
        validate_identifier("capability", &self.capability)?;
        self.resource
            .validate()
            .map_err(|error| ProviderResolutionError::InvalidField {
                field: "resource",
                reason: error.to_string(),
            })?;
        if !is_sha256_digest(&self.policy_digest) {
            return invalid("policyDigest", "must use sha256:<64 hex> format");
        }

        let mut identities = BTreeSet::new();
        let mut selected_consideration = None;
        let mut previous_identity: Option<(&str, &str)> = None;
        for consideration in &self.considered {
            validate_identifier("considered[].extensionId", &consideration.extension_id)?;
            validate_bounded_non_empty(
                "considered[].extensionVersion",
                &consideration.extension_version,
            )?;
            validate_rank(&consideration.rank, "considered[].rank")?;
            let identity = (
                consideration.extension_id.to_ascii_lowercase(),
                consideration.extension_version.clone(),
            );
            if !identities.insert(identity) {
                return Err(ProviderResolutionError::DuplicateCandidate {
                    extension_id: consideration.extension_id.clone(),
                    extension_version: consideration.extension_version.clone(),
                });
            }
            if previous_identity.is_some_and(|previous| {
                previous
                    >= (
                        consideration.extension_id.as_str(),
                        consideration.extension_version.as_str(),
                    )
            }) {
                return invalid(
                    "considered",
                    "must be strictly sorted by extension ID and version",
                );
            }
            previous_identity = Some((
                consideration.extension_id.as_str(),
                consideration.extension_version.as_str(),
            ));
            if consideration.rejections.iter().any(|rejection| {
                rejection
                    .detail
                    .as_deref()
                    .is_some_and(|detail| detail.trim().is_empty())
            }) {
                return invalid("considered[].rejections[].detail", "must not be empty");
            }
            if consideration.eligible != consideration.rejections.is_empty() {
                return invalid(
                    "considered[].eligible",
                    "must equal whether the rejection set is empty",
                );
            }
            if consideration.selected
                && (!consideration.eligible || selected_consideration.is_some())
            {
                return invalid(
                    "considered[].selected",
                    "must identify exactly one eligible provider",
                );
            }
            if consideration.selected {
                selected_consideration = Some(consideration);
            }
        }

        let expected_selected = self
            .considered
            .iter()
            .filter(|consideration| consideration.eligible)
            .min_by_key(|consideration| {
                (
                    consideration.rank.tenant_preference_rank,
                    Reverse(consideration.rank.quality_millis),
                    consideration.rank.estimated_cost_microunits,
                    consideration.extension_id.as_str(),
                    consideration.extension_version.as_str(),
                )
            });
        if selected_consideration.map(|candidate| {
            (
                candidate.extension_id.as_str(),
                candidate.extension_version.as_str(),
            )
        }) != expected_selected.map(|candidate| {
            (
                candidate.extension_id.as_str(),
                candidate.extension_version.as_str(),
            )
        }) {
            return invalid(
                "considered[].selected",
                "must identify the deterministic best eligible rank",
            );
        }

        match (self.status, self.selected.as_ref(), selected_consideration) {
            (ProviderResolutionStatus::Selected, Some(selected), Some(consideration)) => {
                validate_identifier("selected.extensionId", &selected.extension_id)?;
                validate_bounded_non_empty(
                    "selected.extensionVersion",
                    &selected.extension_version,
                )?;
                validate_rank(&selected.rank, "selected.rank")?;
                if selected.extension_id != consideration.extension_id
                    || selected.extension_version != consideration.extension_version
                    || selected.rank != consideration.rank
                {
                    return invalid(
                        "selected",
                        "must match the selected consideration identity and rank",
                    );
                }
            }
            (ProviderResolutionStatus::NoEligibleProvider, None, None) => {}
            _ => {
                return invalid(
                    "status",
                    "must agree with selected and considered provider state",
                );
            }
        }
        Ok(())
    }
}

/// Resolve a semantic capability without minting authority or dispatching the
/// selected provider. The caller must re-read the governing ledger facts when
/// it later mints a token so a stale decision cannot become authority.
pub fn resolve_extension_provider(
    request: &ProviderResolutionRequest,
) -> Result<ProviderResolution, ProviderResolutionError> {
    request.validate()?;

    let evaluations = request
        .candidates
        .iter()
        .map(|candidate| evaluate_candidate(request, candidate))
        .collect::<Vec<_>>();

    let selected_index = evaluations
        .iter()
        .enumerate()
        .filter(|(_, rejections)| rejections.is_empty())
        .min_by_key(|(index, _)| {
            let candidate = &request.candidates[*index];
            (
                candidate.tenant_preference_rank,
                Reverse(candidate.quality_millis),
                candidate.estimated_cost_microunits,
                candidate.extension_id.as_str(),
                candidate.extension_version.as_str(),
            )
        })
        .map(|(index, _)| index);

    let selected = selected_index.map(|index| {
        let candidate = &request.candidates[index];
        ProviderSelection {
            extension_id: candidate.extension_id.clone(),
            extension_version: candidate.extension_version.clone(),
            rank: candidate.rank(),
        }
    });

    let mut considered = request
        .candidates
        .iter()
        .zip(evaluations)
        .enumerate()
        .map(|(index, (candidate, rejections))| ProviderConsideration {
            extension_id: candidate.extension_id.clone(),
            extension_version: candidate.extension_version.clone(),
            eligible: rejections.is_empty(),
            selected: selected_index == Some(index),
            rank: candidate.rank(),
            rejections,
        })
        .collect::<Vec<_>>();
    considered.sort_by(|left, right| {
        left.extension_id
            .cmp(&right.extension_id)
            .then_with(|| left.extension_version.cmp(&right.extension_version))
    });

    Ok(ProviderResolution {
        schema: EXTENSION_PROVIDER_RESOLUTION_SCHEMA.into(),
        company_id: request.company_id,
        capability: request.capability.clone(),
        effect: request.effect,
        resource: request.resource.clone(),
        resolved_at: request.resolved_at,
        policy_digest: request.policy_digest.to_ascii_lowercase(),
        status: if selected.is_some() {
            ProviderResolutionStatus::Selected
        } else {
            ProviderResolutionStatus::NoEligibleProvider
        },
        selected,
        considered,
    })
}

fn evaluate_candidate(
    request: &ProviderResolutionRequest,
    candidate: &ExtensionProviderCandidate,
) -> Vec<ProviderRejection> {
    let mut rejections = Vec::new();
    let mut reject = |code, detail| rejections.push(ProviderRejection { code, detail });

    if candidate.admission_status != ProviderAdmissionStatus::Trusted {
        reject(
            ProviderRejectionCode::AdmissionNotTrusted,
            Some(candidate.admission_status.as_str().into()),
        );
    }
    if !candidate.tenant_enabled {
        reject(ProviderRejectionCode::TenantDisabled, None);
    }
    for denial in &candidate.policy_denials {
        reject(ProviderRejectionCode::PolicyDenied, Some(denial.clone()));
    }
    if candidate.capability != request.capability {
        reject(
            ProviderRejectionCode::CapabilityMismatch,
            Some(candidate.capability.clone()),
        );
    }
    if candidate.effect != request.effect {
        reject(
            ProviderRejectionCode::EffectMismatch,
            Some(effect_name(candidate.effect).into()),
        );
    }
    if !candidate
        .resources
        .iter()
        .any(|resource| resource.permits(&request.resource))
    {
        reject(ProviderRejectionCode::ResourceNotPermitted, None);
    }

    if candidate.health_observed_at > request.resolved_at {
        reject(ProviderRejectionCode::HealthObservationInFuture, None);
    } else if request
        .resolved_at
        .signed_duration_since(candidate.health_observed_at)
        .num_seconds()
        > i64::from(request.constraints.max_health_age_seconds)
    {
        reject(ProviderRejectionCode::HealthStale, None);
    }
    if !request
        .constraints
        .accepted_health
        .contains(&candidate.health_status)
    {
        reject(
            ProviderRejectionCode::HealthUnacceptable,
            Some(candidate.health_status.as_str().into()),
        );
    }
    if !request
        .constraints
        .allowed_residencies
        .iter()
        .any(|residency| residency.eq_ignore_ascii_case(&candidate.residency))
    {
        reject(
            ProviderRejectionCode::ResidencyDenied,
            Some(candidate.residency.clone()),
        );
    }
    for feature in &request.constraints.required_features {
        if !feature.is_supported_by(&candidate.features) {
            reject(
                ProviderRejectionCode::RequiredFeatureMissing,
                Some(feature.as_str().into()),
            );
        }
    }
    if request
        .constraints
        .max_estimated_cost_microunits
        .is_some_and(|ceiling| candidate.estimated_cost_microunits > ceiling)
    {
        reject(ProviderRejectionCode::CostCeilingExceeded, None);
    }
    if request
        .constraints
        .minimum_quality_millis
        .is_some_and(|floor| candidate.quality_millis < floor)
    {
        reject(ProviderRejectionCode::QualityFloorNotMet, None);
    }

    rejections
}

fn validate_identifier(field: &'static str, value: &str) -> Result<(), ProviderResolutionError> {
    if value.is_empty() || value.len() > 256 {
        return invalid(field, "must contain 1..=256 ASCII identifier bytes");
    }
    if !value
        .bytes()
        .next()
        .is_some_and(|byte| byte.is_ascii_alphanumeric())
    {
        return invalid(field, "must start with an ASCII letter or digit");
    }
    if !value.bytes().all(|byte| {
        byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b':' | b'/')
    }) {
        return invalid(field, "contains unsupported identifier characters");
    }
    Ok(())
}

fn validate_bounded_non_empty(
    field: &'static str,
    value: &str,
) -> Result<(), ProviderResolutionError> {
    if value.is_empty()
        || value.len() > 256
        || !value.is_ascii()
        || value
            .bytes()
            .any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control())
    {
        return invalid(
            field,
            "must contain 1..=256 non-whitespace printable ASCII bytes",
        );
    }
    Ok(())
}

fn validate_unique_identifiers(
    field: &'static str,
    values: &[String],
) -> Result<(), ProviderResolutionError> {
    let mut seen = BTreeSet::new();
    for value in values {
        validate_identifier(field, value)?;
        if !seen.insert(value.to_ascii_lowercase()) {
            return invalid(field, "must not contain case-insensitive duplicates");
        }
    }
    Ok(())
}

fn has_duplicates<T: Copy + Ord>(values: &[T]) -> bool {
    let mut seen = BTreeSet::new();
    values.iter().copied().any(|value| !seen.insert(value))
}

fn is_sha256_digest(value: &str) -> bool {
    let Some(hex) = value.strip_prefix("sha256:") else {
        return false;
    };
    hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn validate_rank(rank: &ProviderRank, field: &'static str) -> Result<(), ProviderResolutionError> {
    if rank.quality_millis > 1000 {
        return invalid(field, "qualityMillis must be in 0..=1000");
    }
    if rank.estimated_cost_microunits > MAX_JSON_SAFE_INTEGER {
        return invalid(
            field,
            "estimatedCostMicrounits must be exactly representable as JSON",
        );
    }
    Ok(())
}

const fn effect_name(effect: EffectClass) -> &'static str {
    match effect {
        EffectClass::Pure => "pure",
        EffectClass::ReadOnly => "read_only",
        EffectClass::LocalArtifact => "local_artifact",
        EffectClass::DatabaseMutation => "database_mutation",
        EffectClass::WorkspaceMutation => "workspace_mutation",
        EffectClass::ExternalMutation => "external_mutation",
        EffectClass::FinancialEffect => "financial_effect",
        EffectClass::CommunicationEffect => "communication_effect",
        EffectClass::IdentityOrPermissionChange => "identity_or_permission_change",
        EffectClass::DestructiveEffect => "destructive_effect",
    }
}

fn invalid<T>(
    field: &'static str,
    reason: impl Into<String>,
) -> Result<T, ProviderResolutionError> {
    Err(ProviderResolutionError::InvalidField {
        field,
        reason: reason.into(),
    })
}

#[cfg(test)]
mod tests {
    use chrono::Duration;

    use super::*;

    fn features() -> ExtensionFeatureSet {
        ExtensionFeatureSet {
            streaming: true,
            cancellation: true,
            resumability: false,
            dry_run: true,
            idempotency: true,
            artifact_upload: false,
            prepare_commit_verify: true,
        }
    }

    fn candidate(id: &str, now: DateTime<Utc>) -> ExtensionProviderCandidate {
        ExtensionProviderCandidate {
            extension_id: id.into(),
            extension_version: "1.0.0".into(),
            admission_status: ProviderAdmissionStatus::Trusted,
            tenant_enabled: true,
            policy_denials: Vec::new(),
            capability: "crm.customer.read".into(),
            effect: EffectClass::ReadOnly,
            resources: vec![ExtensionResourceScope::Tenant {
                resource_type: "crm.customer".into(),
            }],
            residency: "ca-central-1".into(),
            health_status: ProviderHealthStatus::Healthy,
            health_observed_at: now - Duration::seconds(5),
            features: features(),
            tenant_preference_rank: 10,
            quality_millis: 900,
            estimated_cost_microunits: 100,
        }
    }

    fn request() -> ProviderResolutionRequest {
        let now = Utc::now();
        ProviderResolutionRequest {
            schema: EXTENSION_PROVIDER_RESOLUTION_SCHEMA.into(),
            company_id: Uuid::new_v4(),
            capability: "crm.customer.read".into(),
            effect: EffectClass::ReadOnly,
            resource: ExtensionResourceScope::Exact {
                resource_type: "crm.customer".into(),
                resource_id: "customer-1".into(),
            },
            resolved_at: now,
            policy_digest: format!("sha256:{}", "a".repeat(64)),
            constraints: ProviderConstraints {
                allowed_residencies: vec!["ca-central-1".into()],
                accepted_health: vec![ProviderHealthStatus::Healthy],
                max_health_age_seconds: 60,
                required_features: vec![ProviderFeature::Idempotency],
                max_estimated_cost_microunits: Some(500),
                minimum_quality_millis: Some(700),
            },
            candidates: vec![candidate("provider.alpha", now)],
        }
    }

    #[test]
    fn hard_gates_cannot_be_overridden_by_a_better_rank() {
        let mut request = request();
        let now = request.resolved_at;
        let mut denied = candidate("provider.denied", now);
        denied.tenant_preference_rank = 0;
        denied.quality_millis = 1000;
        denied.estimated_cost_microunits = 0;
        denied.policy_denials = vec!["customer_data_export_denied".into()];
        request.candidates.push(denied);

        let resolution = resolve_extension_provider(&request).expect("resolve");
        assert_eq!(resolution.status, ProviderResolutionStatus::Selected);
        assert_eq!(
            resolution
                .selected
                .as_ref()
                .map(|provider| provider.extension_id.as_str()),
            Some("provider.alpha")
        );
        let denied = resolution
            .considered
            .iter()
            .find(|candidate| candidate.extension_id == "provider.denied")
            .expect("denied candidate");
        assert_eq!(
            denied.rejections,
            vec![ProviderRejection {
                code: ProviderRejectionCode::PolicyDenied,
                detail: Some("customer_data_export_denied".into()),
            }]
        );
    }

    #[test]
    fn ranking_is_lexicographic_stable_and_input_order_independent() {
        let mut request = request();
        let now = request.resolved_at;
        let mut beta = candidate("provider.beta", now);
        beta.tenant_preference_rank = 5;
        beta.quality_millis = 800;
        beta.estimated_cost_microunits = 10;
        let mut gamma = candidate("provider.gamma", now);
        gamma.tenant_preference_rank = 5;
        gamma.quality_millis = 950;
        gamma.estimated_cost_microunits = 400;
        request.candidates = vec![beta, gamma];

        let first = resolve_extension_provider(&request).expect("first resolution");
        request.candidates.reverse();
        let second = resolve_extension_provider(&request).expect("second resolution");
        assert_eq!(first, second);
        assert_eq!(
            first
                .selected
                .as_ref()
                .map(|provider| provider.extension_id.as_str()),
            Some("provider.gamma")
        );
    }

    #[test]
    fn no_eligible_provider_preserves_all_rejection_evidence() {
        let mut request = request();
        let candidate = &mut request.candidates[0];
        candidate.admission_status = ProviderAdmissionStatus::Quarantined;
        candidate.tenant_enabled = false;
        candidate.health_status = ProviderHealthStatus::Unknown;
        candidate.residency = "us-east-1".into();
        candidate.quality_millis = 100;
        candidate.estimated_cost_microunits = 900;
        candidate.features.idempotency = false;
        candidate.resources = vec![ExtensionResourceScope::Exact {
            resource_type: "crm.customer".into(),
            resource_id: "customer-2".into(),
        }];

        let resolution = resolve_extension_provider(&request).expect("resolve");
        assert_eq!(
            resolution.status,
            ProviderResolutionStatus::NoEligibleProvider
        );
        assert!(resolution.selected.is_none());
        let codes = resolution.considered[0]
            .rejections
            .iter()
            .map(|rejection| rejection.code)
            .collect::<Vec<_>>();
        assert_eq!(
            codes,
            vec![
                ProviderRejectionCode::AdmissionNotTrusted,
                ProviderRejectionCode::TenantDisabled,
                ProviderRejectionCode::ResourceNotPermitted,
                ProviderRejectionCode::HealthUnacceptable,
                ProviderRejectionCode::ResidencyDenied,
                ProviderRejectionCode::RequiredFeatureMissing,
                ProviderRejectionCode::CostCeilingExceeded,
                ProviderRejectionCode::QualityFloorNotMet,
            ]
        );
    }

    #[test]
    fn stale_or_future_health_fails_closed() {
        let mut stale = request();
        stale.candidates[0].health_observed_at = stale.resolved_at - Duration::seconds(61);
        let stale_resolution = resolve_extension_provider(&stale).expect("stale resolution");
        assert_eq!(
            stale_resolution.considered[0].rejections[0].code,
            ProviderRejectionCode::HealthStale
        );

        let mut future = request();
        future.candidates[0].health_observed_at = future.resolved_at + Duration::seconds(1);
        let future_resolution = resolve_extension_provider(&future).expect("future resolution");
        assert_eq!(
            future_resolution.considered[0].rejections[0].code,
            ProviderRejectionCode::HealthObservationInFuture
        );
    }

    #[test]
    fn malformed_or_duplicate_host_snapshots_are_rejected() {
        let mut invalid = request();
        invalid.policy_digest = "sha256:short".into();
        assert!(matches!(
            resolve_extension_provider(&invalid),
            Err(ProviderResolutionError::InvalidField {
                field: "policyDigest",
                ..
            })
        ));

        let mut duplicate = request();
        duplicate.candidates.push(duplicate.candidates[0].clone());
        assert!(matches!(
            resolve_extension_provider(&duplicate),
            Err(ProviderResolutionError::DuplicateCandidate { .. })
        ));

        let mut unsafe_integer = request();
        unsafe_integer.candidates[0].estimated_cost_microunits = MAX_JSON_SAFE_INTEGER + 1;
        assert!(matches!(
            resolve_extension_provider(&unsafe_integer),
            Err(ProviderResolutionError::InvalidField {
                field: "candidates[].estimatedCostMicrounits",
                ..
            })
        ));
    }

    #[test]
    fn serialized_resolution_rejects_selection_or_order_tampering() {
        let resolution = resolve_extension_provider(&request()).expect("resolution");
        assert!(resolution.validate().is_ok());

        let mut mismatched = resolution.clone();
        mismatched.selected.as_mut().expect("selected").extension_id = "provider.other".into();
        assert!(mismatched.validate().is_err());

        let mut unsorted_request = request();
        unsorted_request
            .candidates
            .push(candidate("provider.aaa", unsorted_request.resolved_at));
        let mut unsorted =
            resolve_extension_provider(&unsorted_request).expect("sorted resolution");
        unsorted.considered.reverse();
        assert!(unsorted.validate().is_err());

        let mut rerouted_request = request();
        rerouted_request
            .candidates
            .push(candidate("provider.aaa", rerouted_request.resolved_at));
        let mut rerouted =
            resolve_extension_provider(&rerouted_request).expect("ranked resolution");
        for consideration in &mut rerouted.considered {
            consideration.selected = consideration.extension_id == "provider.alpha";
        }
        let alpha = rerouted
            .considered
            .iter()
            .find(|candidate| candidate.extension_id == "provider.alpha")
            .expect("alpha");
        rerouted.selected = Some(ProviderSelection {
            extension_id: alpha.extension_id.clone(),
            extension_version: alpha.extension_version.clone(),
            rank: alpha.rank.clone(),
        });
        assert!(rerouted.validate().is_err());
    }
}
