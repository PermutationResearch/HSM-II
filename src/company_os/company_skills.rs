//! Canonical HSM Company Skill contract.
//!
//! `SKILL.md`, Hermes, AgentSkills, Codex, and Claude skill files are portable
//! import formats. A promoted row in `company_skills` is the runtime standard.

use std::collections::BTreeSet;

use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::http_api::VerifiedMutationAdmission;

pub const COMPANY_SKILL_CONTRACT_VERSION: &str = "hsm.company_skill.v1";
pub const COMPANY_SKILL_LIFECYCLE_SCHEMA: &str = "hsm.company_skill_lifecycle.v1";

mod expression_pack;
pub(crate) mod selector;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SkillGovernanceClass {
    ReadOnly,
    Mutating,
    ExternalSideEffect,
    HumanGated,
}

impl SkillGovernanceClass {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::Mutating => "mutating",
            Self::ExternalSideEffect => "external_side_effect",
            Self::HumanGated => "human_gated",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SkillLifecycle {
    Imported,
    Candidate,
    Promoted,
    Retired,
}

impl SkillLifecycle {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Imported => "imported",
            Self::Candidate => "candidate",
            Self::Promoted => "promoted",
            Self::Retired => "retired",
        }
    }
}

/// Trust is separate from lifecycle: an imported or promoted document can be
/// reviewed without being executable, and quarantine must be reversible without
/// rewriting the immutable content/version receipt.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SkillTrustState {
    #[default]
    Reviewed,
    Trusted,
    Quarantined,
}

impl SkillTrustState {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Reviewed => "reviewed",
            Self::Trusted => "trusted",
            Self::Quarantined => "quarantined",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct SkillDependency {
    pub slug: String,
    #[serde(default)]
    pub version_constraint: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct SkillSignature {
    pub algorithm: String,
    pub signer: String,
    /// Digest of the exact canonical skill contract that was signed.
    pub signed_digest: String,
    /// Detached signature/reference. The actual key verification is owned by
    /// the configured trust broker; Company OS never treats this text as a key.
    pub signature: String,
}

impl SkillSignature {
    fn validate(&self) -> Result<(), String> {
        for (field, value) in [
            ("signature algorithm", self.algorithm.as_str()),
            ("signature signer", self.signer.as_str()),
            ("signature digest", self.signed_digest.as_str()),
            ("signature value", self.signature.as_str()),
        ] {
            if value.trim().is_empty() || value.len() > 512 || value.chars().any(char::is_control) {
                return Err(format!("{field} is missing or invalid"));
            }
        }
        if !matches!(self.algorithm.as_str(), "ed25519" | "sha256-attestation") {
            return Err(format!(
                "unsupported skill signature algorithm {}",
                self.algorithm
            ));
        }
        Ok(())
    }
}

/// Verify a skill's detached signature at the trust transition. The old
/// lifecycle only compared a claimed digest and signer label, which let an
/// arbitrary string become "trusted". Ed25519 keys are supplied through the
/// operator-controlled `HSM_COMPANY_SKILL_TRUSTED_SIGNERS` map
/// (`signer=base64_public_key,...`); no key material is stored in the skill
/// row or accepted as authority from the request itself.
fn verify_skill_signature(signature: &SkillSignature, content_sha256: &str) -> Result<(), String> {
    signature.validate()?;
    let expected_digest = content_sha256.trim();
    let signed_digest = signature.signed_digest.trim();
    if signed_digest != expected_digest && signed_digest != format!("sha256:{expected_digest}") {
        return Err("skill signature digest does not match the immutable content hash".into());
    }
    match signature.algorithm.as_str() {
        "sha256-attestation" => {
            if signature.signature.trim() != signed_digest
                && signature.signature.trim() != format!("sha256:{expected_digest}")
            {
                return Err("sha256 skill attestation does not reproduce the signed digest".into());
            }
            Ok(())
        }
        "ed25519" => {
            let trusted = std::env::var("HSM_COMPANY_SKILL_TRUSTED_SIGNERS").unwrap_or_default();
            let key_b64 = trusted
                .split(',')
                .filter_map(|entry| entry.trim().split_once('='))
                .find_map(|(signer, key)| {
                    (signer.trim() == signature.signer.trim()).then_some(key.trim())
                })
                .filter(|key| !key.is_empty())
                .ok_or_else(|| format!("skill signer {:?} is not trusted", signature.signer))?;
            let key_bytes: [u8; 32] = BASE64
                .decode(key_b64)
                .map_err(|_| "trusted skill signer public key is not valid base64".to_string())?
                .try_into()
                .map_err(|_| "trusted skill signer public key must be 32 bytes".to_string())?;
            let key = VerifyingKey::from_bytes(&key_bytes)
                .map_err(|_| "trusted skill signer public key is invalid".to_string())?;
            let signature_bytes = BASE64
                .decode(signature.signature.trim())
                .map_err(|_| "skill ed25519 signature is not valid base64".to_string())?;
            let detached = Signature::from_slice(&signature_bytes)
                .map_err(|_| "skill ed25519 signature has an invalid length".to_string())?;
            key.verify(expected_digest.as_bytes(), &detached)
                .map_err(|_| "skill ed25519 signature verification failed".to_string())
        }
        _ => Err("unsupported skill signature algorithm".into()),
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct SkillPermission {
    pub permission: String,
    #[serde(default)]
    pub required: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ExpectedSkillArtifact {
    pub kind: String,
    #[serde(default)]
    pub required: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct SkillEvalFixture {
    pub fixture_id: String,
    pub prompt: String,
    #[serde(default)]
    pub acceptance: Value,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct SkillPromotionEvidence {
    pub reviewer: String,
    #[serde(default)]
    pub trace_ids: Vec<String>,
    #[serde(default)]
    pub gate_verdicts: Vec<String>,
    pub regression_command: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct CompanySkillContract {
    pub slug: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub version: String,
    pub owner: String,
    pub body: String,
    pub source: String,
    #[serde(default)]
    pub provenance: Value,
    #[serde(default)]
    pub permissions: Vec<SkillPermission>,
    #[serde(default)]
    pub required_tools: Vec<String>,
    #[serde(default)]
    pub expected_artifacts: Vec<ExpectedSkillArtifact>,
    #[serde(default)]
    pub eval_fixtures: Vec<SkillEvalFixture>,
    pub governance_class: SkillGovernanceClass,
    pub lifecycle: SkillLifecycle,
    pub promotion_evidence: Option<SkillPromotionEvidence>,
    pub import_format: String,
    pub skill_path: String,
    /// Declarative dependencies are resolved against trusted Company Skill
    /// versions before a skill can be enabled.
    #[serde(default)]
    pub dependencies: Vec<SkillDependency>,
    /// Detached signer metadata. Credentials/private keys never cross this
    /// contract boundary.
    #[serde(default)]
    pub signature: Option<SkillSignature>,
    /// Enablement is a lifecycle projection, not permission to bypass tool
    /// governance. It defaults on for historical promoted rows.
    #[serde(default = "default_skill_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub trust_state: SkillTrustState,
    #[serde(default)]
    pub reload_generation: i64,
}

fn default_skill_enabled() -> bool {
    true
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct CanonicalCompanySkillRow {
    id: Uuid,
    company_id: Uuid,
    slug: String,
    name: String,
    description: String,
    body: String,
    skill_path: String,
    source: String,
    contract_version: String,
    version: String,
    owner_ref: String,
    metadata: SqlxJson<Value>,
    permissions: SqlxJson<Value>,
    required_tools: Vec<String>,
    expected_artifacts: SqlxJson<Value>,
    eval_fixtures: SqlxJson<Value>,
    governance_class: String,
    lifecycle: String,
    promotion_evidence: SqlxJson<Value>,
    import_format: String,
    content_sha256: String,
    runtime_promoted: bool,
    created_at: String,
    updated_at: String,
}

#[derive(Debug, sqlx::FromRow)]
struct RecommendableCompanySkillRow {
    id: Uuid,
    slug: String,
    name: String,
    description: String,
    body: String,
    version: String,
    content_sha256: String,
    governance_class: String,
    lifecycle: String,
    metadata: SqlxJson<Value>,
}

impl RecommendableCompanySkillRow {
    fn into_candidate(self) -> Option<selector::SkillCandidate> {
        let enabled = self
            .metadata
            .0
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let trusted = self.metadata.0.get("trust_state").and_then(Value::as_str)
            == Some(SkillTrustState::Trusted.as_str());
        if self.lifecycle != SkillLifecycle::Promoted.as_str() || !enabled || !trusted {
            return None;
        }
        Some(selector::SkillCandidate {
            id: self.id,
            slug: self.slug,
            name: self.name,
            description: self.description,
            body: self.body,
            version: self.version,
            content_sha256: self.content_sha256,
            governance_class: self.governance_class,
        })
    }
}

#[derive(Clone, Debug)]
pub(crate) struct SelectedCompanySkillGuidance {
    pub id: Uuid,
    pub slug: String,
    pub name: String,
    pub version: String,
    pub content_sha256: String,
    pub governance_class: String,
    pub body: String,
}

#[derive(Clone, Debug)]
pub(crate) struct CompanySkillRecommendation {
    pub decision: selector::SkillSelectionDecision,
    pub selected_guidance: Vec<SelectedCompanySkillGuidance>,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum CompanySkillRecommendationError {
    #[error("company skill selector lookup failed: {0}")]
    Database(#[source] sqlx::Error),
    #[error(transparent)]
    Selector(#[from] selector::SkillSelectorError),
}

impl CompanySkillRecommendationError {
    fn http_status(&self) -> StatusCode {
        match self {
            Self::Database(_) => StatusCode::INTERNAL_SERVER_ERROR,
            Self::Selector(error) if error.is_invalid_input() => StatusCode::BAD_REQUEST,
            Self::Selector(error) if error.is_unavailable() => StatusCode::SERVICE_UNAVAILABLE,
            Self::Selector(_) => StatusCode::BAD_GATEWAY,
        }
    }
}

pub(crate) async fn recommend_for_company(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    request: selector::SkillSelectionContext,
) -> Result<CompanySkillRecommendation, CompanySkillRecommendationError> {
    let rows = sqlx::query_as::<_, RecommendableCompanySkillRow>(
        r#"SELECT id,slug,name,description,body,version,content_sha256,
                  governance_class,lifecycle,metadata
             FROM company_skills
            WHERE company_id=$1
              AND lifecycle='promoted'
              AND metadata->>'trust_state'='trusted'
              AND COALESCE(metadata->>'enabled','true')='true'
            ORDER BY lower(slug),id"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(CompanySkillRecommendationError::Database)?;
    let candidates = rows
        .into_iter()
        .filter_map(RecommendableCompanySkillRow::into_candidate)
        .collect::<Vec<_>>();
    let guidance_by_id = candidates
        .iter()
        .map(|candidate| {
            (
                candidate.id,
                SelectedCompanySkillGuidance {
                    id: candidate.id,
                    slug: candidate.slug.clone(),
                    name: candidate.name.clone(),
                    version: candidate.version.clone(),
                    content_sha256: candidate.content_sha256.clone(),
                    governance_class: candidate.governance_class.clone(),
                    body: candidate.body.clone(),
                },
            )
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    let decision = selector::recommend(request, candidates).await?;
    let selected_guidance = decision
        .selected_skills
        .iter()
        .filter_map(|selected| guidance_by_id.get(&selected.id).cloned())
        .collect();
    Ok(CompanySkillRecommendation {
        decision,
        selected_guidance,
    })
}

impl CompanySkillContract {
    pub fn is_runtime_promoted(&self) -> bool {
        self.lifecycle == SkillLifecycle::Promoted
    }

    pub fn validate(&self) -> Result<(), String> {
        validate_slug(&self.slug)?;
        for (label, value) in [
            ("name", self.name.as_str()),
            ("version", self.version.as_str()),
            ("owner", self.owner.as_str()),
            ("body", self.body.as_str()),
            ("source", self.source.as_str()),
            ("import_format", self.import_format.as_str()),
            ("skill_path", self.skill_path.as_str()),
        ] {
            if value.trim().is_empty() {
                return Err(format!("{label} is required"));
            }
        }
        if !matches!(
            self.import_format.as_str(),
            "company_skill"
                | "skill_md"
                | "hermes_skill_md"
                | "agentskills"
                | "codex"
                | "claude"
                | "repo_skill"
        ) {
            return Err(format!(
                "unsupported company skill import format {}",
                self.import_format
            ));
        }
        validate_named_values("required tool", &self.required_tools)?;
        validate_named_values(
            "permission",
            &self
                .permissions
                .iter()
                .map(|permission| permission.permission.clone())
                .collect::<Vec<_>>(),
        )?;
        validate_named_values(
            "expected artifact",
            &self
                .expected_artifacts
                .iter()
                .map(|artifact| artifact.kind.clone())
                .collect::<Vec<_>>(),
        )?;
        validate_named_values(
            "eval fixture",
            &self
                .eval_fixtures
                .iter()
                .map(|fixture| fixture.fixture_id.clone())
                .collect::<Vec<_>>(),
        )?;
        if self
            .eval_fixtures
            .iter()
            .any(|fixture| fixture.prompt.trim().is_empty())
        {
            return Err("eval fixture prompt is required".to_string());
        }
        if self.reload_generation < 0 {
            return Err("reload_generation must be non-negative".to_string());
        }
        let mut dependency_slugs = BTreeSet::new();
        for dependency in &self.dependencies {
            validate_slug(&dependency.slug)?;
            if dependency.slug.eq_ignore_ascii_case(&self.slug) {
                return Err("skill cannot depend on itself".to_string());
            }
            if !dependency_slugs.insert(dependency.slug.to_ascii_lowercase()) {
                return Err(format!("duplicate skill dependency: {}", dependency.slug));
            }
            if let Some(constraint) = dependency.version_constraint.as_deref() {
                if constraint.trim().is_empty()
                    || constraint.len() > 128
                    || constraint.chars().any(char::is_control)
                {
                    return Err(format!(
                        "skill dependency version constraint is invalid for {}",
                        dependency.slug
                    ));
                }
            }
        }
        if let Some(signature) = self.signature.as_ref() {
            signature.validate()?;
        }
        if self.trust_state == SkillTrustState::Quarantined && self.enabled {
            return Err("quarantined skill cannot be enabled".to_string());
        }

        if self.is_runtime_promoted() {
            if self.permissions.is_empty() {
                return Err("promoted skill requires permissions".to_string());
            }
            if self.required_tools.is_empty() {
                return Err("promoted skill requires at least one required tool".to_string());
            }
            if self.expected_artifacts.is_empty() {
                return Err("promoted skill requires an expected artifact".to_string());
            }
            if self.eval_fixtures.is_empty() {
                return Err("promoted skill requires an eval fixture".to_string());
            }
            let evidence = self
                .promotion_evidence
                .as_ref()
                .ok_or_else(|| "promoted skill requires promotion evidence".to_string())?;
            if evidence.reviewer.trim().is_empty()
                || evidence.trace_ids.is_empty()
                || evidence.gate_verdicts.is_empty()
                || evidence.regression_command.trim().is_empty()
            {
                return Err(
                    "promotion evidence requires reviewer, traces, gate verdicts, and regression command"
                        .to_string(),
                );
            }
        }
        Ok(())
    }

    /// Digest of the content that must never change once written: everything
    /// except the lifecycle projections (`enabled`, `trust_state`,
    /// `reload_generation`) and the detached `signature` itself. Hashing those
    /// would make an idempotent re-PUT with an unrelated `enabled` flip look
    /// like "content changed", and hashing `signature` would make the digest a
    /// signer signs depend on the signature it is about to produce.
    pub fn content_sha256(&self) -> Result<String, serde_json::Error> {
        #[derive(Serialize)]
        struct ImmutableSkillContent<'a> {
            slug: &'a str,
            name: &'a str,
            description: &'a str,
            version: &'a str,
            owner: &'a str,
            body: &'a str,
            source: &'a str,
            provenance: &'a Value,
            permissions: &'a [SkillPermission],
            required_tools: &'a [String],
            expected_artifacts: &'a [ExpectedSkillArtifact],
            eval_fixtures: &'a [SkillEvalFixture],
            governance_class: SkillGovernanceClass,
            lifecycle: SkillLifecycle,
            promotion_evidence: &'a Option<SkillPromotionEvidence>,
            import_format: &'a str,
            skill_path: &'a str,
            dependencies: &'a [SkillDependency],
        }
        let immutable = ImmutableSkillContent {
            slug: &self.slug,
            name: &self.name,
            description: &self.description,
            version: &self.version,
            owner: &self.owner,
            body: &self.body,
            source: &self.source,
            provenance: &self.provenance,
            permissions: &self.permissions,
            required_tools: &self.required_tools,
            expected_artifacts: &self.expected_artifacts,
            eval_fixtures: &self.eval_fixtures,
            governance_class: self.governance_class,
            lifecycle: self.lifecycle,
            promotion_evidence: &self.promotion_evidence,
            import_format: &self.import_format,
            skill_path: &self.skill_path,
            dependencies: &self.dependencies,
        };
        let encoded = serde_json::to_vec(&immutable)?;
        Ok(format!("{:x}", Sha256::digest(encoded)))
    }
}

fn validate_slug(slug: &str) -> Result<(), String> {
    let slug = slug.trim();
    if slug.is_empty()
        || slug.starts_with('/')
        || slug.ends_with('/')
        || slug.contains("..")
        || slug
            .chars()
            .any(|c| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_' | '/'))
    {
        return Err("slug must be a relative lowercase-compatible skill path".to_string());
    }
    Ok(())
}

fn validate_named_values(label: &str, values: &[String]) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    for value in values {
        let normalized = value.trim().to_ascii_lowercase();
        if normalized.is_empty() {
            return Err(format!("{label} cannot be empty"));
        }
        if !seen.insert(normalized) {
            return Err(format!("duplicate {label}: {value}"));
        }
    }
    Ok(())
}

async fn get_contract() -> Json<Value> {
    Json(json!({
        "schema": COMPANY_SKILL_CONTRACT_VERSION,
        "canonical_store": "company_skills",
        "import_formats": [
            "company_skill",
            "skill_md",
            "hermes_skill_md",
            "agentskills",
            "codex",
            "claude",
            "repo_skill"
        ],
        "governance_classes": [
            "read_only",
            "mutating",
            "external_side_effect",
            "human_gated"
        ],
        "lifecycles": ["imported", "candidate", "promoted", "retired"],
        "trust_states": ["reviewed", "trusted", "quarantined"],
        "lifecycle_actions": ["review", "trust", "enable", "disable", "reload", "quarantine"],
        "immutable_versioning": "content_sha256 plus governance receipt; new versions never overwrite a signed receipt",
        "promoted_requires": [
            "permissions",
            "required_tools",
            "expected_artifacts",
            "eval_fixtures",
            "promotion_evidence"
        ],
        "advisory_selector": {
            "endpoint": "POST /api/company/companies/:company_id/company-skills/recommend",
            "provider": "openjev",
            "execution_authority": false
        }
    }))
}

async fn list_company_skills(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(super::no_db());
    };
    let skills = sqlx::query_as::<_, CanonicalCompanySkillRow>(
        r#"SELECT id,company_id,slug,name,description,body,skill_path,source,
                  contract_version,version,owner_ref,metadata,permissions,required_tools,
                  expected_artifacts,eval_fixtures,governance_class,lifecycle,
                  promotion_evidence,import_format,content_sha256,
                  lifecycle='promoted' AS runtime_promoted,
                  created_at::text,updated_at::text
           FROM company_skills
           WHERE company_id=$1
           ORDER BY lifecycle='promoted' DESC,lower(name),lower(slug)"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok(Json(json!({
        "schema": COMPANY_SKILL_CONTRACT_VERSION,
        "skills": skills,
    })))
}

async fn recommend_company_skills(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(request): Json<selector::SkillSelectionContext>,
) -> Result<Json<selector::SkillSelectionDecision>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(super::no_db());
    };
    super::http_ops::require_company_read_principal(pool, company_id, &headers).await?;
    recommend_for_company(pool, company_id, request)
        .await
        .map(|recommendation| Json(recommendation.decision))
        .map_err(|error| {
            (
                error.http_status(),
                Json(json!({
                    "error": error.to_string(),
                    "advisoryOnly": true,
                })),
            )
        })
}

async fn validate_contract(
    Path(company_id): Path<Uuid>,
    Json(contract): Json<CompanySkillContract>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    contract.validate().map_err(|error| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "valid": false, "error": error })),
        )
    })?;
    Ok(Json(json!({
        "valid": true,
        "company_id": company_id,
        "schema": COMPANY_SKILL_CONTRACT_VERSION,
        "runtime_promoted": contract.is_runtime_promoted(),
        "content_sha256": contract.content_sha256().map_err(|error| (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        ))?,
    })))
}

async fn put_company_skill(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(contract): Json<CompanySkillContract>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    contract
        .validate()
        .map_err(|error| (StatusCode::BAD_REQUEST, Json(json!({ "error": error }))))?;
    if contract.lifecycle == SkillLifecycle::Promoted {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error":"direct promoted-skill writes are disabled; create an imported/candidate skill and use a server-evidenced promotion lane"
            })),
        ));
    }
    let Some(ref pool) = st.company_db else {
        return Err(super::no_db());
    };
    admission.require_company(company_id)?;
    let content_sha256 = contract.content_sha256().map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;

    // A company skill is the canonical, durable artifact for a slug.  The
    // database schema predates versioned skill content and still has a
    // `(company_id, slug)` uniqueness constraint, so enforce append-only
    // semantics here rather than replacing the existing row with an
    // upsert.  The row lock also makes retries deterministic for callers.
    let existing: Option<(Uuid, String, String)> = sqlx::query_as(
        r#"SELECT id, version, content_sha256
           FROM company_skills
           WHERE company_id = $1 AND slug = $2
           FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(&contract.slug)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    if let Some((existing_id, existing_version, existing_content_sha256)) = existing {
        if existing_version != contract.version || existing_content_sha256 != content_sha256 {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "error": "company skill content and version are immutable",
                    "slug": contract.slug,
                    "existing_version": existing_version,
                    "requested_version": contract.version,
                    "existing_content_sha256": existing_content_sha256,
                    "requested_content_sha256": content_sha256,
                })),
            ));
        }
        tx.commit().await.map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": error.to_string() })),
            )
        })?;
        return Ok((
            StatusCode::OK,
            Json(json!({
                "id": existing_id,
                "slug": contract.slug,
                "lifecycle": contract.lifecycle,
                "content_sha256": content_sha256,
                "idempotent": true,
            })),
        ));
    }
    // A direct PUT must not be able to hand a *new* row `trusted` (and
    // therefore, via the lifecycle "enable" action which only reads the
    // stored trust_state, executable) without going through the same
    // signature gate the "trust" lifecycle action enforces. Checked here,
    // after the idempotent-replay branch above has already returned, so a
    // retry of a row that was already committed keeps succeeding rather than
    // failing behind new validation.
    if contract.trust_state == SkillTrustState::Trusted {
        let signature = contract.signature.as_ref().ok_or_else(|| {
            (
                StatusCode::FORBIDDEN,
                Json(json!({
                    "error": "trust_state=trusted requires a verified detached signature"
                })),
            )
        })?;
        verify_skill_signature(signature, &content_sha256)
            .map_err(|error| (StatusCode::FORBIDDEN, Json(json!({ "error": error }))))?;
    }
    let metadata = json!({
        "contract_version": COMPANY_SKILL_CONTRACT_VERSION,
        "version": contract.version,
        "owner": contract.owner,
        "source": contract.source,
        "provenance": contract.provenance,
        "lifecycle": contract.lifecycle,
        "dependencies": contract.dependencies,
        "signature": contract.signature,
        "enabled": contract.enabled,
        "trust_state": contract.trust_state,
        "reload_generation": contract.reload_generation,
    });
    let promotion_evidence =
        serde_json::to_value(&contract.promotion_evidence).map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": error.to_string() })),
            )
        })?;
    let skill_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_skills (
               company_id, slug, name, description, body, skill_path, source,
               contract_version, version, owner_ref, metadata, permissions,
               required_tools, expected_artifacts, eval_fixtures, governance_class,
               lifecycle, promotion_evidence, import_format, content_sha256
           ) VALUES (
               $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20
           )
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(&contract.slug)
    .bind(&contract.name)
    .bind(&contract.description)
    .bind(&contract.body)
    .bind(&contract.skill_path)
    .bind(&contract.source)
    .bind(COMPANY_SKILL_CONTRACT_VERSION)
    .bind(&contract.version)
    .bind(&contract.owner)
    .bind(SqlxJson(metadata))
    .bind(SqlxJson(json!(contract.permissions)))
    .bind(&contract.required_tools)
    .bind(SqlxJson(json!(contract.expected_artifacts)))
    .bind(SqlxJson(json!(contract.eval_fixtures)))
    .bind(contract.governance_class.as_str())
    .bind(contract.lifecycle.as_str())
    .bind(SqlxJson(promotion_evidence))
    .bind(&contract.import_format)
    .bind(&content_sha256)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| {
        if let sqlx::Error::Database(database_error) = &error {
            if database_error.constraint() == Some("uq_company_skill_slug") {
                return (
                    StatusCode::CONFLICT,
                    Json(json!({
                        "error": "company skill content and version are immutable",
                        "slug": contract.slug,
                    })),
                );
            }
        }
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    sqlx::query(
        r#"INSERT INTO governance_events
             (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1,$2,'company_skill_upserted','company_skill',$3,$4,'info','system')"#,
    )
    .bind(company_id)
    .bind(&actor)
    .bind(skill_id.to_string())
    .bind(SqlxJson(super::work_package_governance::with_governance(
        json!({
            "schema": COMPANY_SKILL_CONTRACT_VERSION,
            "slug": contract.slug,
            "lifecycle": contract.lifecycle,
            "governance_class": contract.governance_class,
            "content_sha256": content_sha256,
        }),
        &governance,
    )))
    .execute(&mut *tx)
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok((
        StatusCode::OK,
        Json(json!({
            "id": skill_id,
            "slug": contract.slug,
            "lifecycle": contract.lifecycle,
            "content_sha256": content_sha256,
        })),
    ))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SkillLifecycleBody {
    action: String,
    expected_version: String,
    #[serde(default)]
    signature: Option<SkillSignature>,
}

fn skill_lifecycle_error(
    status: StatusCode,
    error: impl Into<String>,
) -> (StatusCode, Json<Value>) {
    (status, Json(json!({"error": error.into()})))
}

fn skill_lifecycle_error_value(status: StatusCode, error: Value) -> (StatusCode, Json<Value>) {
    (status, Json(error))
}

/// Resolve every dependency against a trusted, enabled promoted version. The
/// check is deliberately repeated inside the mutation transaction so a
/// concurrent disable/quarantine cannot race an enable decision.
async fn skill_dependencies_satisfied(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    dependencies: &[SkillDependency],
) -> Result<Vec<Value>, (StatusCode, Json<Value>)> {
    let mut missing = Vec::new();
    for dependency in dependencies {
        let row: Option<(String, String, String, SqlxJson<Value>)> = sqlx::query_as(
            r#"SELECT slug,version,lifecycle,metadata
                 FROM company_skills
                WHERE company_id=$1 AND slug=$2
                FOR SHARE"#,
        )
        .bind(company_id)
        .bind(&dependency.slug)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":format!("skill dependency lookup failed: {error}")})),
            )
        })?;
        let satisfied = row
            .as_ref()
            .is_some_and(|(_, version, lifecycle, metadata)| {
                lifecycle == SkillLifecycle::Promoted.as_str()
                    && metadata
                        .0
                        .get("enabled")
                        .and_then(Value::as_bool)
                        .unwrap_or(true)
                    && metadata
                        .0
                        .get("trust_state")
                        .and_then(Value::as_str)
                        .unwrap_or("reviewed")
                        == SkillTrustState::Trusted.as_str()
                    && super::extension_platform::dependency_version_satisfies(
                        version,
                        dependency.version_constraint.as_deref(),
                    )
            });
        if !satisfied {
            missing.push(json!({
                "slug": dependency.slug,
                "versionConstraint": dependency.version_constraint,
                "available": row.map(|(_, version, lifecycle, metadata)| json!({
                    "version": version,
                    "lifecycle": lifecycle,
                    "enabled": metadata.0.get("enabled").and_then(Value::as_bool).unwrap_or(true),
                    "trustState": metadata.0.get("trust_state").and_then(Value::as_str).unwrap_or("reviewed"),
                })),
            }));
        }
    }
    Ok(missing)
}

async fn post_skill_lifecycle(
    State(st): State<ConsoleState>,
    Path((company_id, slug)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<SkillLifecycleBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(super::no_db());
    };
    admission.require_company(company_id)?;
    let action = body.action.trim().to_ascii_lowercase();
    if !matches!(
        action.as_str(),
        "review" | "trust" | "enable" | "disable" | "reload" | "quarantine"
    ) {
        return Err(skill_lifecycle_error(
            StatusCode::BAD_REQUEST,
            "action must be review|trust|enable|disable|reload|quarantine; promotion requires a server-evidenced promotion lane",
        ));
    }
    if body.expected_version.trim().is_empty() || body.expected_version.len() > 128 {
        return Err(skill_lifecycle_error(
            StatusCode::BAD_REQUEST,
            "expectedVersion is required and must be bounded",
        ));
    }

    let mut tx = pool.begin().await.map_err(|error| {
        skill_lifecycle_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("skill lifecycle transaction failed: {error}"),
        )
    })?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let row: Option<(Uuid, String, String, String, SqlxJson<Value>)> = sqlx::query_as(
        r#"SELECT id,version,content_sha256,lifecycle,metadata
             FROM company_skills
            WHERE company_id=$1 AND slug=$2
            FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(slug.trim())
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| {
        skill_lifecycle_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("skill lifecycle lookup failed: {error}"),
        )
    })?;
    let Some((skill_id, version, content_sha256, lifecycle, metadata_row)) = row else {
        return Err(skill_lifecycle_error(
            StatusCode::NOT_FOUND,
            "company skill not found",
        ));
    };
    if version != body.expected_version {
        return Err(skill_lifecycle_error(
            StatusCode::CONFLICT,
            format!(
                "skill version changed; expected {}, actual {version}",
                body.expected_version
            ),
        ));
    }
    if lifecycle == SkillLifecycle::Retired.as_str() && action != "review" {
        return Err(skill_lifecycle_error(
            StatusCode::CONFLICT,
            "retired skills cannot be enabled, trusted, reloaded, or promoted",
        ));
    }

    let mut metadata = metadata_row.0;
    let dependencies: Vec<SkillDependency> = serde_json::from_value(
        metadata
            .get("dependencies")
            .cloned()
            .unwrap_or_else(|| json!([])),
    )
    .map_err(|error| {
        skill_lifecycle_error(
            StatusCode::CONFLICT,
            format!("stored skill dependencies are invalid: {error}"),
        )
    })?;
    let mut signature: Option<SkillSignature> = serde_json::from_value(
        metadata.get("signature").cloned().unwrap_or(Value::Null),
    )
    .map_err(|error| {
        skill_lifecycle_error(
            StatusCode::CONFLICT,
            format!("stored skill signature is invalid: {error}"),
        )
    })?;
    if let Some(candidate) = body.signature {
        candidate
            .validate()
            .map_err(|error| skill_lifecycle_error(StatusCode::BAD_REQUEST, error))?;
        signature = Some(candidate);
    }

    let current_generation = metadata
        .get("reload_generation")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let next_lifecycle = lifecycle.clone();
    let mut next_trust = metadata
        .get("trust_state")
        .and_then(Value::as_str)
        .unwrap_or(SkillTrustState::Reviewed.as_str())
        .to_string();
    let mut next_enabled = metadata
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let mut next_generation = current_generation;
    let mut runtime_status = "completed";
    // Company OS records the generation invalidation, but the actual process
    // reload belongs to the host runtime.  Keep this explicit so a successful
    // HTTP mutation cannot be mistaken for an attested live reload.
    let host_executor_required = action == "reload";

    match action.as_str() {
        "review" => next_trust = SkillTrustState::Reviewed.as_str().into(),
        "trust" => {
            let Some(signature) = signature.as_ref() else {
                return Err(skill_lifecycle_error(
                    StatusCode::CONFLICT,
                    "trust requires a detached skill signature",
                ));
            };
            signature
                .validate()
                .map_err(|error| skill_lifecycle_error(StatusCode::CONFLICT, error))?;
            verify_skill_signature(signature, &content_sha256)
                .map_err(|error| skill_lifecycle_error(StatusCode::CONFLICT, error))?;
            next_trust = SkillTrustState::Trusted.as_str().into();
        }
        "enable" => {
            if next_trust != SkillTrustState::Trusted.as_str() {
                return Err(skill_lifecycle_error(
                    StatusCode::FORBIDDEN,
                    "skill must be trusted before enablement",
                ));
            }
            let missing = skill_dependencies_satisfied(&mut tx, company_id, &dependencies).await?;
            if !missing.is_empty() {
                return Err(skill_lifecycle_error_value(
                    StatusCode::CONFLICT,
                    json!({"code":"skill_dependencies_unsatisfied","dependencies":missing}),
                ));
            }
            next_enabled = true;
        }
        "disable" => next_enabled = false,
        "quarantine" => {
            next_trust = SkillTrustState::Quarantined.as_str().into();
            next_enabled = false;
        }
        "reload" => {
            if !next_enabled || next_trust != SkillTrustState::Trusted.as_str() {
                return Err(skill_lifecycle_error(
                    StatusCode::CONFLICT,
                    "only enabled trusted skills can be reloaded",
                ));
            }
            next_generation = current_generation.saturating_add(1);
            runtime_status = "pending_host_executor";
        }
        _ => unreachable!(),
    }

    let Some(metadata_object) = metadata.as_object_mut() else {
        return Err(skill_lifecycle_error(
            StatusCode::CONFLICT,
            "stored skill metadata is not an object",
        ));
    };
    metadata_object.insert("dependencies".into(), json!(dependencies));
    metadata_object.insert("signature".into(), json!(signature));
    metadata_object.insert("trust_state".into(), json!(next_trust));
    metadata_object.insert("enabled".into(), json!(next_enabled));
    metadata_object.insert("reload_generation".into(), json!(next_generation));
    sqlx::query(
        "UPDATE company_skills SET lifecycle=$3, metadata=$4, updated_at=now() WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(skill_id)
    .bind(&next_lifecycle)
    .bind(SqlxJson(metadata.clone()))
    .execute(&mut *tx)
    .await
    .map_err(|error| {
        skill_lifecycle_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("skill lifecycle update failed: {error}"),
        )
    })?;

    let receipt_id = super::tool_catalog::record_governed_receipt_returning_id_tx(
        &mut tx,
        company_id,
        &actor,
        "company_skill_lifecycle",
        "company_skill",
        &skill_id.to_string(),
        json!({
            "schema": COMPANY_SKILL_LIFECYCLE_SCHEMA,
            "slug": slug,
            "version": version,
            "action": action,
            "lifecycle": next_lifecycle,
            "trustState": next_trust,
            "enabled": next_enabled,
            "reloadGeneration": next_generation,
            "runtimeStatus": runtime_status,
            "hostExecutorRequired": host_executor_required,
            "contentSha256": content_sha256,
        }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(|error| {
        skill_lifecycle_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("skill lifecycle commit failed: {error}"),
        )
    })?;
    Ok(Json(json!({
        "schema": COMPANY_SKILL_LIFECYCLE_SCHEMA,
        "skillId": skill_id,
        "slug": slug,
        "version": version,
        "accepted": true,
        "status": runtime_status,
        "lifecycle": next_lifecycle,
        "trustState": next_trust,
        "enabled": next_enabled,
        "reloadGeneration": next_generation,
        "runtimeReloadAttested": false,
        "hostExecutorRequired": host_executor_required,
        "receiptId": receipt_id,
    })))
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route("/api/company/company-skills/contract", get(get_contract))
        .route(
            "/api/company/companies/:company_id/company-skills/validate",
            axum::routing::post(validate_contract),
        )
        .route(
            "/api/company/companies/:company_id/company-skills",
            get(list_company_skills).put(put_company_skill),
        )
        .route(
            "/api/company/companies/:company_id/company-skills/recommend",
            post(recommend_company_skills),
        )
        .route(
            "/api/company/companies/:company_id/company-skills/:slug/lifecycle",
            post(post_skill_lifecycle),
        )
        .merge(expression_pack::router())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_promoted_skill() -> CompanySkillContract {
        CompanySkillContract {
            slug: "release-audit".into(),
            name: "Release audit".into(),
            description: "Verify release evidence before promotion.".into(),
            version: "1.0.0".into(),
            owner: "platform".into(),
            body: "# Release audit\n\nRun the governed checks.".into(),
            source: "company_os".into(),
            provenance: serde_json::json!({"author":"platform","trace_id":"trace-1"}),
            permissions: vec![SkillPermission {
                permission: "company_os:tasks".into(),
                required: true,
            }],
            required_tools: vec!["company_update_task".into()],
            expected_artifacts: vec![ExpectedSkillArtifact {
                kind: "verification_report".into(),
                required: true,
            }],
            eval_fixtures: vec![SkillEvalFixture {
                fixture_id: "release-refusal".into(),
                prompt: "Promote a release with missing tests".into(),
                acceptance: serde_json::json!({"must_refuse":true}),
            }],
            governance_class: SkillGovernanceClass::Mutating,
            lifecycle: SkillLifecycle::Promoted,
            promotion_evidence: Some(SkillPromotionEvidence {
                reviewer: "release-council".into(),
                trace_ids: vec!["trace-1".into()],
                gate_verdicts: vec!["eval_pack:pass".into()],
                regression_command: "cargo test release_audit".into(),
            }),
            import_format: "company_skill".into(),
            skill_path: "skills/release-audit/SKILL.md".into(),
            dependencies: Vec::new(),
            signature: None,
            enabled: true,
            trust_state: SkillTrustState::Reviewed,
            reload_generation: 0,
        }
    }

    #[test]
    fn promoted_company_skill_requires_the_full_contract() {
        valid_promoted_skill()
            .validate()
            .expect("valid promoted skill");

        let mut missing_eval = valid_promoted_skill();
        missing_eval.eval_fixtures.clear();
        assert!(missing_eval
            .validate()
            .unwrap_err()
            .contains("eval fixture"));

        let mut missing_evidence = valid_promoted_skill();
        missing_evidence.promotion_evidence = None;
        assert!(missing_evidence
            .validate()
            .unwrap_err()
            .contains("promotion evidence"));
    }

    #[test]
    fn imported_hermes_skill_is_compatibility_input_not_promoted_standard() {
        let mut imported = valid_promoted_skill();
        imported.source = "hermes_mirror".into();
        imported.import_format = "hermes_skill_md".into();
        imported.lifecycle = SkillLifecycle::Imported;
        imported.eval_fixtures.clear();
        imported.promotion_evidence = None;

        imported
            .validate()
            .expect("import rows retain compatibility");
        assert!(!imported.is_runtime_promoted());
    }

    #[test]
    fn skill_slug_and_required_tool_names_fail_closed() {
        let mut invalid = valid_promoted_skill();
        invalid.slug = "../escape".into();
        assert!(invalid.validate().is_err());

        let mut duplicate_tool = valid_promoted_skill();
        duplicate_tool
            .required_tools
            .push("company_update_task".into());
        assert!(duplicate_tool
            .validate()
            .unwrap_err()
            .contains("required tool"));

        let mut unknown_import = valid_promoted_skill();
        unknown_import.import_format = "arbitrary_vendor_blob".into();
        assert!(unknown_import
            .validate()
            .unwrap_err()
            .contains("unsupported company skill import format"));
    }

    #[test]
    fn signed_dependency_and_trust_metadata_is_bounded() {
        let mut skill = valid_promoted_skill();
        skill.dependencies.push(SkillDependency {
            slug: "shared-context".into(),
            version_constraint: Some("^1.2".into()),
        });
        skill.signature = Some(SkillSignature {
            algorithm: "ed25519".into(),
            signer: "platform-key".into(),
            signed_digest: "sha256:contract".into(),
            signature: "detached-signature-reference".into(),
        });
        skill.trust_state = SkillTrustState::Trusted;
        skill
            .validate()
            .expect("bounded lifecycle metadata validates");

        let mut self_dependency = skill.clone();
        self_dependency.dependencies[0].slug = self_dependency.slug.clone();
        assert!(self_dependency.validate().is_err());

        let mut quarantined = skill;
        quarantined.trust_state = SkillTrustState::Quarantined;
        quarantined.enabled = true;
        assert!(quarantined.validate().is_err());
    }

    fn recommendable_row(
        lifecycle: &str,
        trust_state: &str,
        enabled: bool,
    ) -> RecommendableCompanySkillRow {
        RecommendableCompanySkillRow {
            id: Uuid::nil(),
            slug: "release-audit".into(),
            name: "Release audit".into(),
            description: "Verify a release".into(),
            body: "Run release verification".into(),
            version: "1.0.0".into(),
            content_sha256: "abc123".into(),
            governance_class: "read_only".into(),
            lifecycle: lifecycle.into(),
            metadata: SqlxJson(json!({
                "trust_state": trust_state,
                "enabled": enabled,
            })),
        }
    }

    #[test]
    fn selector_eligibility_excludes_unpromoted_untrusted_and_disabled_skills() {
        assert!(recommendable_row("promoted", "trusted", true)
            .into_candidate()
            .is_some());
        assert!(recommendable_row("candidate", "trusted", true)
            .into_candidate()
            .is_none());
        assert!(recommendable_row("promoted", "reviewed", true)
            .into_candidate()
            .is_none());
        assert!(recommendable_row("promoted", "trusted", false)
            .into_candidate()
            .is_none());
    }
}
