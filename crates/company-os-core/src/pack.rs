//! Deterministic Company OS pack discovery and governed context compilation.
//!
//! The host constructs [`AuthenticatedCompanyContext`] only after normal
//! tenant/principal admission.  A pack is then treated as a descriptive input:
//! it can match a task and request connectors or data scopes, but this module
//! intersects those requests with host-supplied availability and grants.
//! Nothing here executes a connector or action.  Consequential proposals must
//! continue through the existing Company OS extension effect and approval
//! gateway.

use chrono::{DateTime, Duration, Utc};
use hsm_api_contract::{
    canonical_input_digest, PackContextBundle, PackContextLimits, PackContextSection, PackManifest,
    PackManifestError, PackPolicyRef, PackResolvedPack, PackSensitivity, PackSourceRef,
    PACK_CONTEXT_BUNDLE_SCHEMA,
};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::BTreeSet;

pub const DEFAULT_CONTEXT_TTL_SECONDS: u64 = 900;
pub const MAX_CONTEXT_TTL_SECONDS: u64 = 86_400;
pub const DEFAULT_CONTEXT_MAX_BYTES: u64 = 256_000;
pub const DEFAULT_CONTEXT_MAX_TOKENS: u64 = 64_000;
/// Protocol compatibility version used by the Company OS pack resolver. It
/// is intentionally independent from an individual Rust crate's package
/// version so pack constraints describe the host contract, not build layout.
pub const COMPANY_OS_VERSION: &str = "1.0.0";

/// Authenticated host context used for deterministic pack selection.
///
/// This type deliberately contains the result of authorization rather than a
/// bearer token.  An embedder must obtain these values from the Company OS
/// admission path; client-provided copies are not authority.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AuthenticatedCompanyContext {
    pub company_id: String,
    pub principal_id: String,
    /// Host-derived stable aliases (for example a company slug) used only
    /// for matching descriptive `companyIds` declarations. They are never
    /// accepted as an authority substitute for `company_id`.
    #[serde(default)]
    pub company_aliases: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub industry: Option<String>,
    pub locale: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// Empty means the host has not imposed an allow-list beyond each
    /// `InstalledPack.active` flag.  Non-empty values are an explicit active
    /// pack allow-list.
    #[serde(default)]
    pub active_pack_ids: BTreeSet<String>,
    /// Connector bindings already made available by the host.  These are not
    /// created by the pack and do not carry endpoint or credential material.
    #[serde(default)]
    pub available_connectors: BTreeSet<String>,
    /// Exact data scopes granted by the host.  Scope matching is exact in v1;
    /// wildcard/prefix semantics are intentionally not inferred.
    #[serde(default)]
    pub permitted_data_scopes: BTreeSet<String>,
    /// Policy identities/digests applied by the host.  Policy contents remain
    /// in the canonical policy store and are not invented by the pack.
    #[serde(default)]
    pub policies: Vec<PackPolicyRef>,
}

/// One pack version installed in a company's registry.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InstalledPack {
    pub manifest: PackManifest,
    #[serde(default)]
    pub active: bool,
    /// Host/company override precedence.  Larger values win before the stable
    /// version and id tie-breakers.
    #[serde(default)]
    pub priority: i32,
}

/// Context references are metadata-only.  The source body stays in the
/// company memory/document store and is fetched only after this bundle's
/// scopes and limits have been accepted by the host.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContextSource {
    pub kind: String,
    pub id: String,
    pub digest: String,
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(default)]
    pub sensitivity: PackSensitivity,
}

impl ContextSource {
    fn source_ref(&self) -> PackSourceRef {
        PackSourceRef {
            kind: self.kind.clone(),
            id: self.id.clone(),
            digest: self.digest.clone(),
            scope: self.scope.clone(),
        }
    }
}

/// All host inputs required for one deterministic discovery/compilation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PackResolutionRequest {
    pub company: AuthenticatedCompanyContext,
    #[serde(default = "default_company_os_version")]
    pub company_os_version: String,
    pub task: String,
    #[serde(default)]
    pub installed_packs: Vec<InstalledPack>,
    pub now: DateTime<Utc>,
    #[serde(default = "default_context_ttl")]
    pub ttl_seconds: u64,
    #[serde(default = "default_context_max_bytes")]
    pub max_context_bytes: u64,
    #[serde(default = "default_context_max_tokens")]
    pub max_context_tokens: u64,
    #[serde(default)]
    pub sensitivity: PackSensitivity,
    #[serde(default)]
    pub sources: Vec<ContextSource>,
}

/// Result of deterministic matching before the context sections are budgeted.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PackResolution {
    pub task: String,
    pub packs: Vec<PackResolvedPack>,
    pub requested_data_scopes: Vec<String>,
    pub granted_data_scopes: Vec<String>,
    pub missing_information: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PackResolutionError {
    InvalidManifest {
        pack_id: String,
        reason: String,
    },
    InvalidContext {
        field: String,
        reason: String,
    },
    DuplicateInstalledPack(String),
    NoMatchingPack {
        task: String,
    },
    MissingConnectors {
        pack_id: String,
        connectors: Vec<String>,
    },
    IncompatibleCompanyOs {
        pack_id: String,
        constraint: String,
        version: String,
    },
    ConflictingPacks {
        left: String,
        right: String,
    },
    Serialization(String),
}

impl std::fmt::Display for PackResolutionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidManifest { pack_id, reason } => {
                write!(formatter, "manifest {pack_id}: {reason}")
            }
            Self::InvalidContext { field, reason } => write!(formatter, "{field}: {reason}"),
            Self::DuplicateInstalledPack(id) => {
                write!(formatter, "duplicate installed pack id '{id}'")
            }
            Self::NoMatchingPack { task } => {
                write!(formatter, "no active pack matches task '{task}'")
            }
            Self::MissingConnectors {
                pack_id,
                connectors,
            } => write!(
                formatter,
                "pack {pack_id} requires unavailable connector(s): {}",
                connectors.join(", ")
            ),
            Self::IncompatibleCompanyOs {
                pack_id,
                constraint,
                version,
            } => write!(
                formatter,
                "pack {pack_id} is incompatible with Company OS {version} (requires {constraint})"
            ),
            Self::ConflictingPacks { left, right } => {
                write!(formatter, "selected packs conflict: {left} and {right}")
            }
            Self::Serialization(reason) => write!(formatter, "serialization: {reason}"),
        }
    }
}

impl std::error::Error for PackResolutionError {}

/// Select every relevant, non-conflicting active pack in deterministic order.
///
/// Selection order is: task/company/industry/locale/role specificity, host
/// priority, semantic version descending, then id ascending.  A candidate
/// that matches the company/task but lacks a required connector is not
/// silently downgraded: if it is the only usable candidate, resolution fails
/// closed with [`PackResolutionError::MissingConnectors`].
#[allow(
    clippy::excessive_nesting,
    reason = "deterministic pack conflict resolution"
)]
pub fn resolve_packs(
    request: &PackResolutionRequest,
) -> Result<PackResolution, PackResolutionError> {
    validate_request_shape(request)?;

    let mut seen_ids = BTreeSet::new();
    for installed in &request.installed_packs {
        installed
            .manifest
            .validate()
            .map_err(|error| invalid_manifest(&installed.manifest, error))?;
        let normalized = installed.manifest.id.to_ascii_lowercase();
        if !seen_ids.insert(normalized) {
            return Err(PackResolutionError::DuplicateInstalledPack(
                installed.manifest.id.clone(),
            ));
        }
    }

    let task = request.task.trim();
    let mut candidates = Vec::new();
    let mut missing_connector_candidates = Vec::new();
    let mut incompatible_candidates = Vec::new();

    for installed in &request.installed_packs {
        let manifest = &installed.manifest;
        if !installed.active
            || (!request.company.active_pack_ids.is_empty()
                && !contains_folded(&request.company.active_pack_ids, &manifest.id))
        {
            continue;
        }
        if !contains_folded(&manifest.supported_tasks, task) {
            continue;
        }
        if !version_satisfies(&request.company_os_version, &manifest.compatible_company_os) {
            incompatible_candidates
                .push((manifest.id.clone(), manifest.compatible_company_os.clone()));
            continue;
        }

        let mut score = 100_i64;
        let mut reasons = vec![format!("task:{task}")];
        let mut company_specificity = 0_i64;
        let mut locale_specificity = 0_i64;
        let mut role_specificity = 0_i64;

        if !manifest.company_ids.is_empty() {
            let company_match = contains_folded(&manifest.company_ids, &request.company.company_id)
                || request
                    .company
                    .company_aliases
                    .iter()
                    .any(|alias| contains_folded(&manifest.company_ids, alias));
            if !company_match {
                continue;
            }
            score += 10_000;
            company_specificity = 2;
            if contains_folded(&manifest.company_ids, &request.company.company_id) {
                reasons.push("company:exact".into());
            } else {
                reasons.push("company:host_alias".into());
            }
        } else {
            reasons.push("company:any".into());
        }

        if !manifest.industries.is_empty() {
            let Some(industry) = request.company.industry.as_deref() else {
                continue;
            };
            if !contains_folded(&manifest.industries, industry) {
                continue;
            }
            score += 1_000;
            reasons.push("industry:exact".into());
        } else {
            reasons.push("industry:any".into());
        }

        if !manifest.locales.is_empty() {
            let Some(locale) = request.company.locale.split_whitespace().next() else {
                continue;
            };
            if contains_folded(&manifest.locales, locale) {
                score += 100;
                locale_specificity = 2;
                reasons.push("locale:exact".into());
            } else if manifest
                .locales
                .iter()
                .any(|candidate| language_part(candidate) == language_part(locale))
            {
                score += 50;
                locale_specificity = 1;
                reasons.push("locale:language".into());
            } else {
                continue;
            }
        } else {
            reasons.push("locale:any".into());
        }

        if !manifest.roles.is_empty() {
            let Some(role) = request.company.role.as_deref() else {
                continue;
            };
            if !contains_folded(&manifest.roles, role) {
                continue;
            }
            score += 25;
            role_specificity = 1;
            reasons.push("role:exact".into());
        } else {
            reasons.push("role:any".into());
        }

        let required_connectors = manifest
            .connectors
            .iter()
            .chain(manifest.requires.iter())
            .cloned()
            .collect::<Vec<_>>();
        let required_connectors = unique_sorted(required_connectors);
        let missing_connectors = required_connectors
            .iter()
            .filter(|required| !contains_folded(&request.company.available_connectors, required))
            .cloned()
            .collect::<Vec<_>>();
        if !missing_connectors.is_empty() {
            missing_connector_candidates.push((manifest.id.clone(), missing_connectors));
            continue;
        }

        candidates.push(MatchCandidate {
            installed,
            score: score + i64::from(installed.priority),
            reasons,
            company_specificity,
            locale_specificity,
            role_specificity,
        });
    }

    if candidates.is_empty() {
        missing_connector_candidates.sort_by(|left, right| left.0.cmp(&right.0));
        if let Some((pack_id, connectors)) = missing_connector_candidates.into_iter().next() {
            return Err(PackResolutionError::MissingConnectors {
                pack_id,
                connectors,
            });
        }
        incompatible_candidates.sort_by(|left, right| left.0.cmp(&right.0));
        if let Some((pack_id, constraint)) = incompatible_candidates.into_iter().next() {
            return Err(PackResolutionError::IncompatibleCompanyOs {
                pack_id,
                constraint,
                version: request.company_os_version.clone(),
            });
        }
        return Err(PackResolutionError::NoMatchingPack {
            task: task.to_owned(),
        });
    }

    candidates.sort_by(compare_candidates);
    for left_index in 0..candidates.len() {
        for right_index in (left_index + 1)..candidates.len() {
            let left = &candidates[left_index].installed.manifest;
            let right = &candidates[right_index].installed.manifest;
            if contains_folded(&left.conflicts_with, &right.id)
                || contains_folded(&right.conflicts_with, &left.id)
            {
                let (left_id, right_id) = if left.id <= right.id {
                    (left.id.clone(), right.id.clone())
                } else {
                    (right.id.clone(), left.id.clone())
                };
                return Err(PackResolutionError::ConflictingPacks {
                    left: left_id,
                    right: right_id,
                });
            }
        }
    }

    let mut packs = Vec::with_capacity(candidates.len());
    let mut requested_data_scopes = BTreeSet::new();
    let mut granted_data_scopes = BTreeSet::new();
    let mut missing_information = Vec::new();

    for candidate in candidates {
        let manifest = &candidate.installed.manifest;
        let digest = manifest
            .canonical_digest()
            .map_err(|error| invalid_manifest(manifest, error))?;
        let requested = unique_sorted(manifest.data_scopes.clone());
        let granted = requested
            .iter()
            .filter(|scope| contains_folded(&request.company.permitted_data_scopes, scope))
            .cloned()
            .collect::<Vec<_>>();
        for scope in &requested {
            requested_data_scopes.insert(scope.clone());
            if !granted.iter().any(|granted| granted == scope) {
                missing_information.push(format!("data_scope_not_granted:{scope}"));
            }
        }
        for scope in &granted {
            granted_data_scopes.insert(scope.clone());
        }
        packs.push(PackResolvedPack {
            id: manifest.id.clone(),
            version: manifest.version.clone(),
            digest,
            score: candidate.score,
            match_reasons: candidate.reasons,
            requested_data_scopes: requested,
            granted_data_scopes: granted,
        });
    }

    if request.company.policies.is_empty() {
        missing_information.push("policy_context_missing".into());
    }
    missing_information.sort();
    missing_information.dedup();

    Ok(PackResolution {
        task: task.to_owned(),
        packs,
        requested_data_scopes: requested_data_scopes.into_iter().collect(),
        granted_data_scopes: granted_data_scopes.into_iter().collect(),
        missing_information,
    })
}

/// Compile the resolved pack selection and host-provided source metadata into
/// the governed bundle consumed by a provider adapter.
pub fn compile_context_bundle(
    request: &PackResolutionRequest,
) -> Result<PackContextBundle, PackResolutionError> {
    let resolution = resolve_packs(request)?;
    let limits = PackContextLimits {
        max_bytes: request.max_context_bytes,
        max_tokens: request.max_context_tokens,
        sensitivity: request.sensitivity,
    };

    let mut missing_information = resolution.missing_information;
    let mut source_inputs = request.sources.clone();
    source_inputs.sort_by(|left, right| {
        left.kind
            .cmp(&right.kind)
            .then_with(|| left.id.cmp(&right.id))
            .then_with(|| left.digest.cmp(&right.digest))
    });

    let mut sections = Vec::with_capacity(source_inputs.len());
    let mut included_bytes = 0_u64;
    let granted_scopes = resolution
        .granted_data_scopes
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>();
    for source in source_inputs {
        validate_source(&source)?;
        let source_ref = source.source_ref();
        let section_id = format!("source/{}/{}", source.kind, source.id);
        let omission_reason = if source
            .scope
            .as_deref()
            .is_some_and(|scope| !contains_folded(&granted_scopes, scope))
        {
            Some("scope_not_granted".to_owned())
        } else if source.sensitivity > limits.sensitivity {
            Some("sensitivity_ceiling".to_owned())
        } else if source.bytes > limits.max_bytes.saturating_sub(included_bytes) {
            Some("context_byte_budget".to_owned())
        } else {
            included_bytes = included_bytes.saturating_add(source.bytes);
            None
        };
        if let Some(reason) = &omission_reason {
            missing_information.push(format!("source_omitted:{section_id}:{reason}"));
        }
        sections.push(PackContextSection {
            id: section_id,
            source: source_ref,
            included: omission_reason.is_none(),
            bytes: source.bytes,
            omission_reason,
        });
    }
    missing_information.sort();
    missing_information.dedup();

    let mut policies = request.company.policies.clone();
    policies.sort_by(|left, right| {
        left.id
            .cmp(&right.id)
            .then_with(|| left.digest.cmp(&right.digest))
    });
    for policy in &policies {
        validate_policy(policy)?;
    }

    let mut provenance = Vec::new();
    for pack in &resolution.packs {
        provenance.push(PackSourceRef {
            kind: "pack_manifest".into(),
            id: format!("{}@{}", pack.id, pack.version),
            digest: pack.digest.clone(),
            scope: None,
        });
    }
    provenance.extend(policies.iter().map(|policy| PackSourceRef {
        kind: "policy".into(),
        id: policy.id.clone(),
        digest: policy.digest.clone(),
        scope: None,
    }));
    provenance.extend(sections.iter().map(|section| section.source.clone()));
    provenance.sort_by(|left, right| {
        left.kind
            .cmp(&right.kind)
            .then_with(|| left.id.cmp(&right.id))
            .then_with(|| left.digest.cmp(&right.digest))
    });
    provenance.dedup();

    let mut permissions_used = resolution.granted_data_scopes.clone();
    for pack in &resolution.packs {
        let manifest = request
            .installed_packs
            .iter()
            .find(|installed| installed.manifest.id == pack.id)
            .ok_or_else(|| PackResolutionError::InvalidContext {
                field: "packs".into(),
                reason: format!("resolved pack {} disappeared during compilation", pack.id),
            })?;
        permissions_used.extend(
            manifest
                .manifest
                .connectors
                .iter()
                .chain(manifest.manifest.requires.iter())
                .map(|connector| format!("connector:{connector}")),
        );
    }
    permissions_used.sort();
    permissions_used.dedup();

    let mut bundle = PackContextBundle {
        schema: PACK_CONTEXT_BUNDLE_SCHEMA.into(),
        company_id: request.company.company_id.clone(),
        principal_id: request.company.principal_id.clone(),
        task: resolution.task,
        locale: request.company.locale.clone(),
        role: request.company.role.clone(),
        packs: resolution.packs,
        policies,
        requested_data_scopes: resolution.requested_data_scopes,
        granted_data_scopes: resolution.granted_data_scopes,
        permissions_used,
        provenance,
        sections,
        missing_information,
        expires_at: request.now + Duration::seconds(request.ttl_seconds as i64),
        limits,
        digest: String::new(),
    };
    bundle.digest = digest_without_field(&bundle, "digest")?;
    Ok(bundle)
}

/// Compute the digest of a descriptive action proposal before the existing
/// host-owned policy/effect gateway receives it.  This helper never returns an
/// execution token and never evaluates or bypasses approval.
pub fn pack_action_proposal_digest(
    proposal: &hsm_api_contract::PackActionProposal,
) -> Result<String, PackResolutionError> {
    if proposal.schema != hsm_api_contract::PACK_ACTION_PROPOSAL_SCHEMA {
        return Err(PackResolutionError::InvalidContext {
            field: "proposal.schema".into(),
            reason: format!("expected {}", hsm_api_contract::PACK_ACTION_PROPOSAL_SCHEMA),
        });
    }
    for (field, value) in [
        ("proposal.companyId", proposal.company_id.as_str()),
        ("proposal.principalId", proposal.principal_id.as_str()),
        ("proposal.task", proposal.task.as_str()),
        ("proposal.packId", proposal.pack_id.as_str()),
        ("proposal.packVersion", proposal.pack_version.as_str()),
        ("proposal.action", proposal.action.as_str()),
    ] {
        if value.trim().is_empty() || value.chars().any(char::is_control) {
            return Err(PackResolutionError::InvalidContext {
                field: field.into(),
                reason: "must be a non-empty non-control string".into(),
            });
        }
    }
    let value = serde_json::to_value(proposal)
        .map_err(|error| PackResolutionError::Serialization(error.to_string()))?;
    Ok(canonical_input_digest(&value))
}

struct MatchCandidate<'a> {
    installed: &'a InstalledPack,
    score: i64,
    reasons: Vec<String>,
    company_specificity: i64,
    locale_specificity: i64,
    role_specificity: i64,
}

fn compare_candidates(left: &MatchCandidate<'_>, right: &MatchCandidate<'_>) -> Ordering {
    right
        .score
        .cmp(&left.score)
        .then_with(|| right.installed.priority.cmp(&left.installed.priority))
        .then_with(|| right.company_specificity.cmp(&left.company_specificity))
        .then_with(|| right.locale_specificity.cmp(&left.locale_specificity))
        .then_with(|| right.role_specificity.cmp(&left.role_specificity))
        .then_with(|| {
            compare_semver(
                &right.installed.manifest.version,
                &left.installed.manifest.version,
            )
        })
        .then_with(|| left.installed.manifest.id.cmp(&right.installed.manifest.id))
}

fn compare_semver(left: &str, right: &str) -> Ordering {
    let left = semver_key(left);
    let right = semver_key(right);
    left.cmp(&right)
}

fn semver_key(value: &str) -> (u64, u64, u64, String) {
    let core = value.split(['-', '+']).next().unwrap_or(value);
    let mut parts = core.split('.').map(|part| part.parse::<u64>().unwrap_or(0));
    (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        value.to_owned(),
    )
}

fn validate_request_shape(request: &PackResolutionRequest) -> Result<(), PackResolutionError> {
    validate_context_string("company.companyId", &request.company.company_id)?;
    validate_context_string("company.principalId", &request.company.principal_id)?;
    validate_semver_context("companyOsVersion", &request.company_os_version)?;
    validate_context_string("company.locale", &request.company.locale)?;
    validate_context_string("task", &request.task)?;
    if request.ttl_seconds == 0 || request.ttl_seconds > MAX_CONTEXT_TTL_SECONDS {
        return Err(PackResolutionError::InvalidContext {
            field: "ttlSeconds".into(),
            reason: format!("must be in 1..={MAX_CONTEXT_TTL_SECONDS}"),
        });
    }
    if request.max_context_bytes == 0 {
        return Err(PackResolutionError::InvalidContext {
            field: "maxContextBytes".into(),
            reason: "must be positive".into(),
        });
    }
    if request.max_context_tokens == 0 {
        return Err(PackResolutionError::InvalidContext {
            field: "maxContextTokens".into(),
            reason: "must be positive".into(),
        });
    }
    for policy in &request.company.policies {
        validate_policy(policy)?;
    }
    Ok(())
}

fn validate_source(source: &ContextSource) -> Result<(), PackResolutionError> {
    validate_context_string("source.kind", &source.kind)?;
    validate_context_string("source.id", &source.id)?;
    validate_sha256("source.digest", &source.digest)?;
    if let Some(scope) = source.scope.as_deref() {
        validate_context_string("source.scope", scope)?;
    }
    Ok(())
}

fn validate_policy(policy: &PackPolicyRef) -> Result<(), PackResolutionError> {
    validate_context_string("policy.id", &policy.id)?;
    validate_sha256("policy.digest", &policy.digest)
}

fn validate_context_string(field: &'static str, value: &str) -> Result<(), PackResolutionError> {
    if value.trim().is_empty() || value.len() > 4096 || value.chars().any(char::is_control) {
        return Err(PackResolutionError::InvalidContext {
            field: field.into(),
            reason: "must be non-empty, bounded, and free of control characters".into(),
        });
    }
    Ok(())
}

fn validate_sha256(field: &'static str, value: &str) -> Result<(), PackResolutionError> {
    let valid = value
        .strip_prefix("sha256:")
        .is_some_and(|hex| hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()));
    if !valid {
        return Err(PackResolutionError::InvalidContext {
            field: field.into(),
            reason: "must use sha256:<64 hex characters> format".into(),
        });
    }
    Ok(())
}

fn digest_without_field<T: Serialize>(
    value: &T,
    field: &str,
) -> Result<String, PackResolutionError> {
    let mut json = serde_json::to_value(value)
        .map_err(|error| PackResolutionError::Serialization(error.to_string()))?;
    if let serde_json::Value::Object(object) = &mut json {
        object.remove(field);
    }
    Ok(canonical_input_digest(&json))
}

fn invalid_manifest(manifest: &PackManifest, error: PackManifestError) -> PackResolutionError {
    PackResolutionError::InvalidManifest {
        pack_id: manifest.id.clone(),
        reason: error.to_string(),
    }
}

fn contains_folded<'a, I>(values: I, candidate: &str) -> bool
where
    I: IntoIterator<Item = &'a String>,
{
    values
        .into_iter()
        .any(|value| value.eq_ignore_ascii_case(candidate))
}

fn unique_sorted(mut values: Vec<String>) -> Vec<String> {
    values.sort();
    values.dedup_by(|left, right| left.eq_ignore_ascii_case(right));
    values
}

fn language_part(locale: &str) -> &str {
    locale.split('-').next().unwrap_or(locale)
}

fn version_satisfies(candidate: &str, constraint: &str) -> bool {
    let constraint = constraint.trim();
    let (operator, required) = if let Some(value) = constraint.strip_prefix(">=") {
        (">=", value)
    } else if let Some(value) = constraint.strip_prefix('^') {
        ("^", value)
    } else if let Some(value) = constraint.strip_prefix('~') {
        ("~", value)
    } else if let Some(value) = constraint.strip_prefix('=') {
        ("=", value)
    } else {
        ("=", constraint)
    };
    if !is_semver_context(candidate) || !is_semver_context(required.trim()) {
        return false;
    }
    match operator {
        ">=" => compare_semver(candidate, required.trim()) != Ordering::Less,
        "^" => {
            let candidate_key = semver_key(candidate);
            let required_key = semver_key(required.trim());
            candidate_key.0 == required_key.0
                && compare_semver(candidate, required.trim()) != Ordering::Less
        }
        "~" => {
            let candidate_key = semver_key(candidate);
            let required_key = semver_key(required.trim());
            candidate_key.0 == required_key.0
                && candidate_key.1 == required_key.1
                && compare_semver(candidate, required.trim()) != Ordering::Less
        }
        "=" => candidate == required.trim(),
        _ => false,
    }
}

fn validate_semver_context(field: &'static str, value: &str) -> Result<(), PackResolutionError> {
    if !is_semver_context(value) {
        return Err(PackResolutionError::InvalidContext {
            field: field.into(),
            reason: "must use major.minor.patch semantic versioning".into(),
        });
    }
    Ok(())
}

fn is_semver_context(value: &str) -> bool {
    let core = value.split(['-', '+']).next().unwrap_or(value);
    let parts = core.split('.').collect::<Vec<_>>();
    parts.len() == 3
        && parts.iter().all(|part| {
            !part.is_empty()
                && part.len() <= 10
                && part.bytes().all(|byte| byte.is_ascii_digit())
                && (part.len() == 1 || !part.starts_with('0'))
        })
}

fn default_context_ttl() -> u64 {
    DEFAULT_CONTEXT_TTL_SECONDS
}

fn default_company_os_version() -> String {
    COMPANY_OS_VERSION.into()
}

fn default_context_max_bytes() -> u64 {
    DEFAULT_CONTEXT_MAX_BYTES
}

fn default_context_max_tokens() -> u64 {
    DEFAULT_CONTEXT_MAX_TOKENS
}

#[cfg(test)]
mod tests {
    use super::*;
    use hsm_api_contract::{
        PackContentRefs, PackRiskLevel, PACK_ACTION_PROPOSAL_SCHEMA, PACK_KIND,
        PACK_MANIFEST_SCHEMA,
    };
    use std::collections::BTreeMap;

    fn manifest(id: &str, company_specific: bool) -> PackManifest {
        PackManifest {
            schema: PACK_MANIFEST_SCHEMA.into(),
            kind: PACK_KIND.into(),
            id: id.into(),
            version: "1.0.0".into(),
            publisher: "company-os".into(),
            name: id.into(),
            description: None,
            company_ids: if company_specific {
                vec!["gestion-velora".into()]
            } else {
                Vec::new()
            },
            industries: vec!["property-management".into()],
            roles: vec!["property-manager".into()],
            locales: vec!["fr-CA".into(), "en-CA".into()],
            provides: vec!["workflows".into()],
            supported_tasks: vec!["prepare_board_minutes".into()],
            required_approvals: vec!["board_document_distribution".into()],
            requires: vec!["document-storage".into()],
            connectors: vec!["document-storage".into()],
            data_scopes: vec!["company.profile".into(), "meetings.read".into()],
            risk_levels: BTreeMap::from([("prepare_board_minutes".into(), PackRiskLevel::Medium)]),
            conflicts_with: Vec::new(),
            compatible_company_os: ">=1.0.0".into(),
            tests: Vec::new(),
            retention: BTreeMap::new(),
            content: PackContentRefs::default(),
            digest: None,
        }
    }

    fn request(packs: Vec<InstalledPack>) -> PackResolutionRequest {
        PackResolutionRequest {
            company: AuthenticatedCompanyContext {
                company_id: "gestion-velora".into(),
                principal_id: "principal-1".into(),
                company_aliases: BTreeSet::new(),
                industry: Some("property-management".into()),
                locale: "fr-CA".into(),
                role: Some("property-manager".into()),
                active_pack_ids: BTreeSet::new(),
                available_connectors: BTreeSet::from(["document-storage".into()]),
                permitted_data_scopes: BTreeSet::from(["company.profile".into()]),
                policies: vec![PackPolicyRef {
                    id: "default-company-policy".into(),
                    digest: format!("sha256:{}", "a".repeat(64)),
                }],
            },
            company_os_version: "1.0.0".into(),
            task: "prepare_board_minutes".into(),
            installed_packs: packs,
            now: DateTime::parse_from_rfc3339("2026-09-03T12:00:00Z")
                .expect("date")
                .with_timezone(&Utc),
            ttl_seconds: 900,
            max_context_bytes: 100,
            max_context_tokens: 1_000,
            sensitivity: PackSensitivity::Internal,
            sources: vec![ContextSource {
                kind: "meeting".into(),
                id: "meeting-1".into(),
                digest: format!("sha256:{}", "b".repeat(64)),
                bytes: 40,
                scope: Some("company.profile".into()),
                sensitivity: PackSensitivity::Internal,
            }],
        }
    }

    #[test]
    fn company_specific_pack_precedes_generic_pack_deterministically() {
        let result = resolve_packs(&request(vec![
            InstalledPack {
                manifest: manifest("generic-property", false),
                active: true,
                priority: 100,
            },
            InstalledPack {
                manifest: manifest("gestion-velora", true),
                active: true,
                priority: 0,
            },
        ]))
        .expect("matching packs");

        assert_eq!(result.packs[0].id, "gestion-velora");
        assert_eq!(result.packs[1].id, "generic-property");
        assert_eq!(result.granted_data_scopes, vec!["company.profile"]);
        assert!(result
            .missing_information
            .contains(&"data_scope_not_granted:meetings.read".into()));
    }

    #[test]
    fn unavailable_required_connector_fails_closed() {
        let mut input = request(vec![InstalledPack {
            manifest: manifest("gestion-velora", true),
            active: true,
            priority: 0,
        }]);
        input.company.available_connectors.clear();
        let error = resolve_packs(&input).expect_err("connector must be required");
        assert!(matches!(
            error,
            PackResolutionError::MissingConnectors { .. }
        ));
    }

    #[test]
    fn incompatible_company_os_version_fails_closed() {
        let mut pack = manifest("gestion-velora", true);
        pack.compatible_company_os = "^1.0.0".into();
        let mut input = request(vec![InstalledPack {
            manifest: pack,
            active: true,
            priority: 0,
        }]);
        input.company_os_version = "2.0.0".into();
        let error = resolve_packs(&input).expect_err("incompatible host must refuse");
        assert!(matches!(
            error,
            PackResolutionError::IncompatibleCompanyOs { .. }
        ));
    }

    #[test]
    fn conflicting_selected_packs_fail_closed() {
        let mut left = manifest("pack-a", false);
        left.conflicts_with = vec!["pack-b".into()];
        let right = manifest("pack-b", false);
        let error = resolve_packs(&request(vec![
            InstalledPack {
                manifest: left,
                active: true,
                priority: 0,
            },
            InstalledPack {
                manifest: right,
                active: true,
                priority: 0,
            },
        ]))
        .expect_err("conflict must fail closed");
        assert!(matches!(
            error,
            PackResolutionError::ConflictingPacks { .. }
        ));
    }

    #[test]
    fn context_bundle_keeps_provenance_scopes_expiry_and_limits() {
        let input = request(vec![InstalledPack {
            manifest: manifest("gestion-velora", true),
            active: true,
            priority: 0,
        }]);
        let bundle = compile_context_bundle(&input).expect("bundle");

        assert_eq!(bundle.schema, PACK_CONTEXT_BUNDLE_SCHEMA);
        assert_eq!(bundle.company_id, "gestion-velora");
        assert_eq!(bundle.granted_data_scopes, vec!["company.profile"]);
        assert_eq!(bundle.limits.max_bytes, 100);
        assert_eq!(bundle.expires_at, input.now + Duration::seconds(900));
        assert!(bundle
            .provenance
            .iter()
            .any(|source| source.kind == "pack_manifest"));
        assert!(bundle.sections[0].included);
        assert!(bundle.digest.starts_with("sha256:"));
    }

    #[test]
    fn action_proposal_digest_is_only_a_digest_and_not_an_authorization() {
        let proposal = hsm_api_contract::PackActionProposal {
            schema: PACK_ACTION_PROPOSAL_SCHEMA.into(),
            company_id: "company-1".into(),
            principal_id: "principal-1".into(),
            task: "prepare_invoice".into(),
            pack_id: "gestion-velora".into(),
            pack_version: "1.0.0".into(),
            action: "send_invoice".into(),
            effect: hsm_api_contract::EffectClass::FinancialEffect,
            input_digest: format!("sha256:{}", "c".repeat(64)),
            required_approval: Some("invoice_send".into()),
        };
        let digest = pack_action_proposal_digest(&proposal).expect("proposal digest");
        assert!(digest.starts_with("sha256:"));
    }

    #[test]
    fn source_over_budget_is_recorded_as_omitted() {
        let mut input = request(vec![InstalledPack {
            manifest: manifest("gestion-velora", true),
            active: true,
            priority: 0,
        }]);
        input.sources[0].bytes = 101;
        let bundle = compile_context_bundle(&input).expect("bundle still compiles");
        assert!(!bundle.sections[0].included);
        assert_eq!(
            bundle.sections[0].omission_reason.as_deref(),
            Some("context_byte_budget")
        );
    }
}
