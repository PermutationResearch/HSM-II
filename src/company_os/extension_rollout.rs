//! Tenant-scoped extension admission and rollout mutations.
//!
//! Global registry trust is necessary but never sufficient. These APIs hold
//! the tenant rollout lock, re-read exact registry identity/trust generation,
//! write a governance receipt, advance the CAS projection, and append the
//! matching immutable event in one transaction.

use chrono::{DateTime, Utc};
use hsm_api_contract::extension_provider_resolution::{
    ExtensionProviderCandidate, ProviderAdmissionStatus, ProviderResolution,
    ProviderResolutionRequest, resolve_extension_provider,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::{FromRow, PgPool, Postgres, Transaction};
use uuid::Uuid;

const MAX_ACTOR_BYTES: usize = 256;
const MAX_REASON_BYTES: usize = 2048;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionRolloutStatus {
    Admitted,
    Canary,
    Active,
    Superseded,
    Quarantined,
    Disabled,
}

impl ExtensionRolloutStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Admitted => "admitted",
            Self::Canary => "canary",
            Self::Active => "active",
            Self::Superseded => "superseded",
            Self::Quarantined => "quarantined",
            Self::Disabled => "disabled",
        }
    }

    fn parse(value: &str) -> Result<Self, ExtensionRolloutError> {
        match value {
            "admitted" => Ok(Self::Admitted),
            "canary" => Ok(Self::Canary),
            "active" => Ok(Self::Active),
            "superseded" => Ok(Self::Superseded),
            "quarantined" => Ok(Self::Quarantined),
            "disabled" => Ok(Self::Disabled),
            other => Err(ExtensionRolloutError::Invalid(format!(
                "stored rollout status '{other}' is invalid"
            ))),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionConformanceEvidence {
    pub suite: String,
    pub digest: String,
    pub passed_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionCanaryPolicy {
    pub traffic_bps: i32,
    pub cohort_digest: String,
    pub started_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionRolloutEntry {
    pub rollout_id: Uuid,
    pub company_id: Uuid,
    pub extension_row_id: Uuid,
    pub extension_id: String,
    pub extension_version: String,
    pub status: ExtensionRolloutStatus,
    pub state_version: i64,
    pub admitted_manifest_hash: String,
    pub admitted_generation_epoch: i64,
    pub conformance: ExtensionConformanceEvidence,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canary: Option<ExtensionCanaryPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub predecessor_extension_row_id: Option<Uuid>,
    pub latest_receipt_id: Uuid,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionRolloutCas {
    pub rollout_id: Uuid,
    pub state_version: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionPromotionResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded: Option<ExtensionRolloutEntry>,
    pub active: ExtensionRolloutEntry,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionRollbackResult {
    pub superseded: ExtensionRolloutEntry,
    pub restored: ExtensionRolloutEntry,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionProviderProjection {
    pub rollout_id: Uuid,
    pub extension_row_id: Uuid,
    pub rollout_status: ExtensionRolloutStatus,
    pub rollout_state_version: i64,
    pub manifest_hash: String,
    pub generation_epoch: i64,
    pub conformance_digest: String,
    pub candidate: ExtensionProviderCandidate,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordedProviderResolution {
    pub receipt_id: Uuid,
    pub resolution: ProviderResolution,
}

#[derive(Debug)]
pub enum ExtensionRolloutError {
    Db(sqlx::Error),
    Invalid(String),
    Conflict(String),
    NotFound,
}

impl std::fmt::Display for ExtensionRolloutError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Db(error) => write!(formatter, "extension rollout database error: {error}"),
            Self::Invalid(message) => write!(formatter, "invalid extension rollout: {message}"),
            Self::Conflict(message) => write!(formatter, "extension rollout conflict: {message}"),
            Self::NotFound => write!(formatter, "extension rollout not found"),
        }
    }
}

impl std::error::Error for ExtensionRolloutError {}

impl From<sqlx::Error> for ExtensionRolloutError {
    fn from(error: sqlx::Error) -> Self {
        Self::Db(error)
    }
}

#[derive(FromRow)]
struct RolloutDbRow {
    rollout_id: Uuid,
    company_id: Uuid,
    extension_row_id: Uuid,
    extension_id: String,
    extension_version: String,
    status: String,
    state_version: i64,
    admitted_manifest_hash: String,
    admitted_generation_epoch: i64,
    conformance_suite: String,
    conformance_digest: String,
    conformance_passed_at: DateTime<Utc>,
    conformance_expires_at: DateTime<Utc>,
    canary_traffic_bps: Option<i32>,
    canary_cohort_digest: Option<String>,
    canary_started_at: Option<DateTime<Utc>>,
    canary_ends_at: Option<DateTime<Utc>>,
    predecessor_extension_row_id: Option<Uuid>,
    latest_receipt_id: Uuid,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(FromRow)]
struct ExtensionAuthorityRow {
    id: Uuid,
    extension_id: String,
    version: String,
    manifest_hash: String,
    status: String,
    generation_epoch: i64,
}

fn rollout_entry(row: RolloutDbRow) -> Result<ExtensionRolloutEntry, ExtensionRolloutError> {
    let canary = match (
        row.canary_traffic_bps,
        row.canary_cohort_digest,
        row.canary_started_at,
        row.canary_ends_at,
    ) {
        (Some(traffic_bps), Some(cohort_digest), Some(started_at), Some(ends_at)) => {
            Some(ExtensionCanaryPolicy {
                traffic_bps,
                cohort_digest,
                started_at,
                ends_at,
            })
        }
        (None, None, None, None) => None,
        _ => {
            return Err(ExtensionRolloutError::Invalid(
                "stored canary fields are internally inconsistent".into(),
            ));
        }
    };
    Ok(ExtensionRolloutEntry {
        rollout_id: row.rollout_id,
        company_id: row.company_id,
        extension_row_id: row.extension_row_id,
        extension_id: row.extension_id,
        extension_version: row.extension_version,
        status: ExtensionRolloutStatus::parse(&row.status)?,
        state_version: row.state_version,
        admitted_manifest_hash: row.admitted_manifest_hash,
        admitted_generation_epoch: row.admitted_generation_epoch,
        conformance: ExtensionConformanceEvidence {
            suite: row.conformance_suite,
            digest: row.conformance_digest,
            passed_at: row.conformance_passed_at,
            expires_at: row.conformance_expires_at,
        },
        canary,
        predecessor_extension_row_id: row.predecessor_extension_row_id,
        latest_receipt_id: row.latest_receipt_id,
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}

fn validate_digest(value: &str, field: &str) -> Result<(), ExtensionRolloutError> {
    let Some(hex) = value.strip_prefix("sha256:") else {
        return Err(ExtensionRolloutError::Invalid(format!(
            "{field} must use sha256:<64 hex>"
        )));
    };
    if hex.len() != 64 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(ExtensionRolloutError::Invalid(format!(
            "{field} must use sha256:<64 hex>"
        )));
    }
    Ok(())
}

fn validate_evidence(
    evidence: &ExtensionConformanceEvidence,
    now: DateTime<Utc>,
) -> Result<(), ExtensionRolloutError> {
    if evidence.suite.is_empty()
        || !evidence.suite.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b':' | b'/')
        })
    {
        return Err(ExtensionRolloutError::Invalid(
            "conformance suite must be a semantic identifier".into(),
        ));
    }
    validate_digest(&evidence.digest, "conformance digest")?;
    if evidence.passed_at > now || evidence.expires_at <= now {
        return Err(ExtensionRolloutError::Invalid(
            "conformance evidence must be already passed and not expired".into(),
        ));
    }
    Ok(())
}

fn validate_canary(
    policy: &ExtensionCanaryPolicy,
    now: DateTime<Utc>,
) -> Result<(), ExtensionRolloutError> {
    if !(1..=9999).contains(&policy.traffic_bps) {
        return Err(ExtensionRolloutError::Invalid(
            "canary traffic must be in 1..=9999 basis points".into(),
        ));
    }
    validate_digest(&policy.cohort_digest, "canary cohort digest")?;
    if policy.started_at > now || policy.ends_at <= now || policy.ends_at <= policy.started_at {
        return Err(ExtensionRolloutError::Invalid(
            "canary window must have started and end in the future".into(),
        ));
    }
    Ok(())
}

fn validate_actor_reason(actor: &str, reason: &str) -> Result<(), ExtensionRolloutError> {
    if actor.trim().is_empty() || actor.len() > MAX_ACTOR_BYTES {
        return Err(ExtensionRolloutError::Invalid(
            "actor must contain 1..=256 canonical bytes".into(),
        ));
    }
    if reason.trim().is_empty() || reason.len() > MAX_REASON_BYTES {
        return Err(ExtensionRolloutError::Invalid(
            "reason must contain 1..=2048 canonical bytes".into(),
        ));
    }
    Ok(())
}

async fn load_authority_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    extension_row_id: Uuid,
) -> Result<ExtensionAuthorityRow, ExtensionRolloutError> {
    sqlx::query_as::<_, ExtensionAuthorityRow>(
        r#"SELECT id, extension_id, version, manifest_hash, status, generation_epoch
             FROM company_extensions
            WHERE company_id=$1 AND id=$2
            FOR SHARE"#,
    )
    .bind(company_id)
    .bind(extension_row_id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(ExtensionRolloutError::NotFound)
}

fn require_trusted(authority: &ExtensionAuthorityRow) -> Result<(), ExtensionRolloutError> {
    if authority.status != "trusted" {
        return Err(ExtensionRolloutError::Conflict(format!(
            "extension {}@{} is not globally trusted",
            authority.extension_id, authority.version
        )));
    }
    Ok(())
}

fn require_current_authority(
    rollout: &RolloutDbRow,
    authority: &ExtensionAuthorityRow,
    now: DateTime<Utc>,
) -> Result<(), ExtensionRolloutError> {
    require_trusted(authority)?;
    if authority.id != rollout.extension_row_id
        || authority.extension_id != rollout.extension_id
        || authority.version != rollout.extension_version
        || authority.manifest_hash != rollout.admitted_manifest_hash
        || authority.generation_epoch != rollout.admitted_generation_epoch
    {
        return Err(ExtensionRolloutError::Conflict(
            "rollout authority is stale relative to the canonical registry".into(),
        ));
    }
    validate_evidence(
        &ExtensionConformanceEvidence {
            suite: rollout.conformance_suite.clone(),
            digest: rollout.conformance_digest.clone(),
            passed_at: rollout.conformance_passed_at,
            expires_at: rollout.conformance_expires_at,
        },
        now,
    )
}

async fn load_rollout_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    rollout_id: Uuid,
) -> Result<RolloutDbRow, ExtensionRolloutError> {
    sqlx::query_as::<_, RolloutDbRow>(
        r#"SELECT rollout_id, company_id, extension_row_id, extension_id,
                  extension_version, status, state_version, admitted_manifest_hash,
                  admitted_generation_epoch, conformance_suite, conformance_digest,
                  conformance_passed_at, conformance_expires_at, canary_traffic_bps,
                  canary_cohort_digest, canary_started_at, canary_ends_at,
                  predecessor_extension_row_id, latest_receipt_id, created_at, updated_at
             FROM company_extension_tenant_rollouts
            WHERE company_id=$1 AND rollout_id=$2
            FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(rollout_id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(ExtensionRolloutError::NotFound)
}

async fn lock_extension_rollouts_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    extension_id: &str,
) -> Result<Vec<RolloutDbRow>, ExtensionRolloutError> {
    Ok(sqlx::query_as::<_, RolloutDbRow>(
        r#"SELECT rollout_id, company_id, extension_row_id, extension_id,
                  extension_version, status, state_version, admitted_manifest_hash,
                  admitted_generation_epoch, conformance_suite, conformance_digest,
                  conformance_passed_at, conformance_expires_at, canary_traffic_bps,
                  canary_cohort_digest, canary_started_at, canary_ends_at,
                  predecessor_extension_row_id, latest_receipt_id, created_at, updated_at
             FROM company_extension_tenant_rollouts
            WHERE company_id=$1 AND extension_id=$2
            ORDER BY rollout_id
            FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(extension_id)
    .fetch_all(&mut **tx)
    .await?)
}

async fn rollout_identity(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    rollout_id: Uuid,
) -> Result<String, ExtensionRolloutError> {
    sqlx::query_scalar(
        r#"SELECT extension_id
             FROM company_extension_tenant_rollouts
            WHERE company_id=$1 AND rollout_id=$2"#,
    )
    .bind(company_id)
    .bind(rollout_id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(ExtensionRolloutError::NotFound)
}

async fn append_receipt(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    rollout_id: Uuid,
    authority: &ExtensionAuthorityRow,
    status: ExtensionRolloutStatus,
    state_version: i64,
    actor: &str,
    reason: &str,
) -> Result<Uuid, ExtensionRolloutError> {
    let action = format!("extension_rollout_{}", status.as_str());
    Ok(sqlx::query_scalar(
        r#"INSERT INTO governance_events
               (company_id, actor, origin, action, subject_type, subject_id, payload)
           VALUES ($1,$2,'system',$3,'company_extension_rollout',$4,$5)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(action)
    .bind(rollout_id.to_string())
    .bind(json!({
        "schema": "hsm.company_os.extension_rollout_receipt.v1",
        "extensionRowId": authority.id,
        "extensionId": authority.extension_id,
        "extensionVersion": authority.version,
        "manifestHash": authority.manifest_hash,
        "generationEpoch": authority.generation_epoch,
        "status": status,
        "stateVersion": state_version,
        "reason": reason,
    }))
    .fetch_one(&mut **tx)
    .await?)
}

async fn append_event(
    tx: &mut Transaction<'_, Postgres>,
    entry: &ExtensionRolloutEntry,
    from_status: Option<ExtensionRolloutStatus>,
    actor: &str,
    reason: &str,
) -> Result<(), ExtensionRolloutError> {
    sqlx::query(
        r#"INSERT INTO company_extension_tenant_rollout_events
              (company_id, rollout_id, sequence, extension_row_id, extension_id,
               extension_version, from_status, to_status, admitted_manifest_hash,
               admitted_generation_epoch, conformance_suite, conformance_digest,
               conformance_passed_at, conformance_expires_at, canary_traffic_bps,
               canary_cohort_digest, canary_started_at, canary_ends_at,
               predecessor_extension_row_id, receipt_id, actor, reason)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,
                   $15,$16,$17,$18,$19,$20,$21,$22)"#,
    )
    .bind(entry.company_id)
    .bind(entry.rollout_id)
    .bind(entry.state_version)
    .bind(entry.extension_row_id)
    .bind(&entry.extension_id)
    .bind(&entry.extension_version)
    .bind(from_status.map(ExtensionRolloutStatus::as_str))
    .bind(entry.status.as_str())
    .bind(&entry.admitted_manifest_hash)
    .bind(entry.admitted_generation_epoch)
    .bind(&entry.conformance.suite)
    .bind(&entry.conformance.digest)
    .bind(entry.conformance.passed_at)
    .bind(entry.conformance.expires_at)
    .bind(entry.canary.as_ref().map(|policy| policy.traffic_bps))
    .bind(entry.canary.as_ref().map(|policy| &policy.cohort_digest))
    .bind(entry.canary.as_ref().map(|policy| policy.started_at))
    .bind(entry.canary.as_ref().map(|policy| policy.ends_at))
    .bind(entry.predecessor_extension_row_id)
    .bind(entry.latest_receipt_id)
    .bind(actor)
    .bind(reason)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Admit one exact globally-trusted registry version for tenant rollout.
pub async fn admit_extension_version(
    pool: &PgPool,
    company_id: Uuid,
    extension_row_id: Uuid,
    evidence: ExtensionConformanceEvidence,
    actor: &str,
    reason: &str,
) -> Result<ExtensionRolloutEntry, ExtensionRolloutError> {
    let now = Utc::now();
    validate_evidence(&evidence, now)?;
    validate_actor_reason(actor, reason)?;
    let rollout_id = Uuid::new_v4();
    let mut tx = pool.begin().await?;
    let authority = load_authority_tx(&mut tx, company_id, extension_row_id).await?;
    require_trusted(&authority)?;
    let receipt_id = append_receipt(
        &mut tx,
        company_id,
        rollout_id,
        &authority,
        ExtensionRolloutStatus::Admitted,
        1,
        actor,
        reason,
    )
    .await?;
    let row = sqlx::query_as::<_, RolloutDbRow>(
        r#"INSERT INTO company_extension_tenant_rollouts
              (rollout_id, company_id, extension_row_id, extension_id,
               extension_version, status, state_version, admitted_manifest_hash,
               admitted_generation_epoch, conformance_suite, conformance_digest,
               conformance_passed_at, conformance_expires_at, latest_receipt_id)
           VALUES ($1,$2,$3,$4,$5,'admitted',1,$6,$7,$8,$9,$10,$11,$12)
           RETURNING rollout_id, company_id, extension_row_id, extension_id,
                     extension_version, status, state_version, admitted_manifest_hash,
                     admitted_generation_epoch, conformance_suite, conformance_digest,
                     conformance_passed_at, conformance_expires_at, canary_traffic_bps,
                     canary_cohort_digest, canary_started_at, canary_ends_at,
                     predecessor_extension_row_id, latest_receipt_id, created_at, updated_at"#,
    )
    .bind(rollout_id)
    .bind(company_id)
    .bind(authority.id)
    .bind(&authority.extension_id)
    .bind(&authority.version)
    .bind(&authority.manifest_hash)
    .bind(authority.generation_epoch)
    .bind(&evidence.suite)
    .bind(&evidence.digest)
    .bind(evidence.passed_at)
    .bind(evidence.expires_at)
    .bind(receipt_id)
    .fetch_one(&mut *tx)
    .await?;
    let entry = rollout_entry(row)?;
    append_event(&mut tx, &entry, None, actor, reason).await?;
    tx.commit().await?;
    Ok(entry)
}

async fn transition_one(
    pool: &PgPool,
    company_id: Uuid,
    rollout_id: Uuid,
    expected_version: i64,
    target: ExtensionRolloutStatus,
    canary: Option<ExtensionCanaryPolicy>,
    actor: &str,
    reason: &str,
) -> Result<ExtensionRolloutEntry, ExtensionRolloutError> {
    let now = Utc::now();
    validate_actor_reason(actor, reason)?;
    if let Some(policy) = canary.as_ref() {
        validate_canary(policy, now)?;
    }
    if (target == ExtensionRolloutStatus::Canary) != canary.is_some() {
        return Err(ExtensionRolloutError::Invalid(
            "canary policy must be present exactly for a canary transition".into(),
        ));
    }
    let mut tx = pool.begin().await?;
    let current_row = load_rollout_tx(&mut tx, company_id, rollout_id).await?;
    if current_row.state_version != expected_version {
        return Err(ExtensionRolloutError::Conflict(format!(
            "expected state version {expected_version}, found {}",
            current_row.state_version
        )));
    }
    let from = ExtensionRolloutStatus::parse(&current_row.status)?;
    let authority = load_authority_tx(&mut tx, company_id, current_row.extension_row_id).await?;
    if matches!(
        target,
        ExtensionRolloutStatus::Canary | ExtensionRolloutStatus::Active
    ) {
        require_current_authority(&current_row, &authority, now)?;
    }
    let legal = match target {
        ExtensionRolloutStatus::Canary => from == ExtensionRolloutStatus::Admitted,
        ExtensionRolloutStatus::Quarantined | ExtensionRolloutStatus::Disabled => matches!(
            from,
            ExtensionRolloutStatus::Admitted
                | ExtensionRolloutStatus::Canary
                | ExtensionRolloutStatus::Active
                | ExtensionRolloutStatus::Superseded
        ),
        _ => false,
    };
    if !legal {
        return Err(ExtensionRolloutError::Conflict(format!(
            "illegal rollout transition from {} to {}",
            from.as_str(),
            target.as_str()
        )));
    }
    let next_version = expected_version + 1;
    let receipt_id = append_receipt(
        &mut tx,
        company_id,
        rollout_id,
        &authority,
        target,
        next_version,
        actor,
        reason,
    )
    .await?;
    let row = sqlx::query_as::<_, RolloutDbRow>(
        r#"UPDATE company_extension_tenant_rollouts
              SET status=$3, state_version=$4, latest_receipt_id=$5,
                  canary_traffic_bps=$6, canary_cohort_digest=$7,
                  canary_started_at=$8, canary_ends_at=$9
            WHERE company_id=$1 AND rollout_id=$2 AND state_version=$10
            RETURNING rollout_id, company_id, extension_row_id, extension_id,
                      extension_version, status, state_version, admitted_manifest_hash,
                      admitted_generation_epoch, conformance_suite, conformance_digest,
                      conformance_passed_at, conformance_expires_at, canary_traffic_bps,
                      canary_cohort_digest, canary_started_at, canary_ends_at,
                      predecessor_extension_row_id, latest_receipt_id, created_at, updated_at"#,
    )
    .bind(company_id)
    .bind(rollout_id)
    .bind(target.as_str())
    .bind(next_version)
    .bind(receipt_id)
    .bind(canary.as_ref().map(|policy| policy.traffic_bps))
    .bind(canary.as_ref().map(|policy| &policy.cohort_digest))
    .bind(canary.as_ref().map(|policy| policy.started_at))
    .bind(canary.as_ref().map(|policy| policy.ends_at))
    .bind(expected_version)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ExtensionRolloutError::Conflict("rollout CAS lost".into()))?;
    let entry = rollout_entry(row)?;
    append_event(&mut tx, &entry, Some(from), actor, reason).await?;
    tx.commit().await?;
    Ok(entry)
}

pub async fn start_extension_canary(
    pool: &PgPool,
    company_id: Uuid,
    rollout_id: Uuid,
    expected_version: i64,
    policy: ExtensionCanaryPolicy,
    actor: &str,
    reason: &str,
) -> Result<ExtensionRolloutEntry, ExtensionRolloutError> {
    transition_one(
        pool,
        company_id,
        rollout_id,
        expected_version,
        ExtensionRolloutStatus::Canary,
        Some(policy),
        actor,
        reason,
    )
    .await
}

pub async fn quarantine_extension_version(
    pool: &PgPool,
    company_id: Uuid,
    rollout_id: Uuid,
    expected_version: i64,
    actor: &str,
    reason: &str,
) -> Result<ExtensionRolloutEntry, ExtensionRolloutError> {
    transition_one(
        pool,
        company_id,
        rollout_id,
        expected_version,
        ExtensionRolloutStatus::Quarantined,
        None,
        actor,
        reason,
    )
    .await
}

pub async fn disable_extension_version(
    pool: &PgPool,
    company_id: Uuid,
    rollout_id: Uuid,
    expected_version: i64,
    actor: &str,
    reason: &str,
) -> Result<ExtensionRolloutEntry, ExtensionRolloutError> {
    transition_one(
        pool,
        company_id,
        rollout_id,
        expected_version,
        ExtensionRolloutStatus::Disabled,
        None,
        actor,
        reason,
    )
    .await
}

/// Re-admit a quarantined or disabled exact version using fresh conformance
/// evidence and the registry's current trust snapshot.
pub async fn readmit_extension_version(
    pool: &PgPool,
    company_id: Uuid,
    rollout_id: Uuid,
    expected_version: i64,
    evidence: ExtensionConformanceEvidence,
    actor: &str,
    reason: &str,
) -> Result<ExtensionRolloutEntry, ExtensionRolloutError> {
    let now = Utc::now();
    validate_evidence(&evidence, now)?;
    validate_actor_reason(actor, reason)?;
    let mut tx = pool.begin().await?;
    let current = load_rollout_tx(&mut tx, company_id, rollout_id).await?;
    if current.state_version != expected_version {
        return Err(ExtensionRolloutError::Conflict(format!(
            "expected state version {expected_version}, found {}",
            current.state_version
        )));
    }
    let from = ExtensionRolloutStatus::parse(&current.status)?;
    if !matches!(
        from,
        ExtensionRolloutStatus::Quarantined | ExtensionRolloutStatus::Disabled
    ) {
        return Err(ExtensionRolloutError::Conflict(format!(
            "only quarantined or disabled versions may be re-admitted, found {}",
            from.as_str()
        )));
    }
    let authority = load_authority_tx(&mut tx, company_id, current.extension_row_id).await?;
    require_trusted(&authority)?;
    let next_version = expected_version + 1;
    let receipt_id = append_receipt(
        &mut tx,
        company_id,
        rollout_id,
        &authority,
        ExtensionRolloutStatus::Admitted,
        next_version,
        actor,
        reason,
    )
    .await?;
    let row = sqlx::query_as::<_, RolloutDbRow>(
        r#"UPDATE company_extension_tenant_rollouts
              SET status='admitted', state_version=$3,
                  admitted_manifest_hash=$4, admitted_generation_epoch=$5,
                  conformance_suite=$6, conformance_digest=$7,
                  conformance_passed_at=$8, conformance_expires_at=$9,
                  canary_traffic_bps=NULL, canary_cohort_digest=NULL,
                  canary_started_at=NULL, canary_ends_at=NULL,
                  predecessor_extension_row_id=NULL, latest_receipt_id=$10
            WHERE company_id=$1 AND rollout_id=$2 AND state_version=$11
        RETURNING rollout_id, company_id, extension_row_id, extension_id,
                  extension_version, status, state_version, admitted_manifest_hash,
                  admitted_generation_epoch, conformance_suite, conformance_digest,
                  conformance_passed_at, conformance_expires_at, canary_traffic_bps,
                  canary_cohort_digest, canary_started_at, canary_ends_at,
                  predecessor_extension_row_id, latest_receipt_id, created_at, updated_at"#,
    )
    .bind(company_id)
    .bind(rollout_id)
    .bind(next_version)
    .bind(&authority.manifest_hash)
    .bind(authority.generation_epoch)
    .bind(&evidence.suite)
    .bind(&evidence.digest)
    .bind(evidence.passed_at)
    .bind(evidence.expires_at)
    .bind(receipt_id)
    .bind(expected_version)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ExtensionRolloutError::Conflict("rollout CAS lost".into()))?;
    let entry = rollout_entry(row)?;
    append_event(&mut tx, &entry, Some(from), actor, reason).await?;
    tx.commit().await?;
    Ok(entry)
}

/// Atomically promote an admitted/canary version and supersede the exact
/// current active version. The optional active CAS must exactly match reality.
pub async fn promote_extension_version(
    pool: &PgPool,
    company_id: Uuid,
    target: ExtensionRolloutCas,
    expected_active: Option<ExtensionRolloutCas>,
    actor: &str,
    reason: &str,
) -> Result<ExtensionPromotionResult, ExtensionRolloutError> {
    let now = Utc::now();
    validate_actor_reason(actor, reason)?;
    let mut tx = pool.begin().await?;
    let extension_id = rollout_identity(&mut tx, company_id, target.rollout_id).await?;
    let rows = lock_extension_rollouts_tx(&mut tx, company_id, &extension_id).await?;
    let target_row = rows
        .iter()
        .find(|row| row.rollout_id == target.rollout_id)
        .ok_or(ExtensionRolloutError::NotFound)?;
    if target_row.state_version != target.state_version {
        return Err(ExtensionRolloutError::Conflict(format!(
            "target expected state version {}, found {}",
            target.state_version, target_row.state_version
        )));
    }
    let target_from = ExtensionRolloutStatus::parse(&target_row.status)?;
    if !matches!(
        target_from,
        ExtensionRolloutStatus::Admitted | ExtensionRolloutStatus::Canary
    ) {
        return Err(ExtensionRolloutError::Conflict(format!(
            "promotion target must be admitted or canary, found {}",
            target_from.as_str()
        )));
    }
    let active_row = rows.iter().find(|row| row.status == "active");
    match (expected_active, active_row) {
        (None, None) => {}
        (Some(expected), Some(actual))
            if expected.rollout_id == actual.rollout_id
                && expected.state_version == actual.state_version => {}
        (expected, actual) => {
            return Err(ExtensionRolloutError::Conflict(format!(
                "active rollout CAS mismatch: expected {expected:?}, found {:?}",
                actual.map(|row| ExtensionRolloutCas {
                    rollout_id: row.rollout_id,
                    state_version: row.state_version,
                })
            )));
        }
    }
    let target_authority =
        load_authority_tx(&mut tx, company_id, target_row.extension_row_id).await?;
    require_current_authority(target_row, &target_authority, now)?;

    let superseded = if let Some(active) = active_row {
        let authority = load_authority_tx(&mut tx, company_id, active.extension_row_id).await?;
        let next_version = active.state_version + 1;
        let receipt_id = append_receipt(
            &mut tx,
            company_id,
            active.rollout_id,
            &authority,
            ExtensionRolloutStatus::Superseded,
            next_version,
            actor,
            reason,
        )
        .await?;
        let updated = sqlx::query_as::<_, RolloutDbRow>(
            r#"UPDATE company_extension_tenant_rollouts
                  SET status='superseded', state_version=$3, latest_receipt_id=$4,
                      canary_traffic_bps=NULL, canary_cohort_digest=NULL,
                      canary_started_at=NULL, canary_ends_at=NULL
                WHERE company_id=$1 AND rollout_id=$2 AND state_version=$5
            RETURNING rollout_id, company_id, extension_row_id, extension_id,
                      extension_version, status, state_version, admitted_manifest_hash,
                      admitted_generation_epoch, conformance_suite, conformance_digest,
                      conformance_passed_at, conformance_expires_at, canary_traffic_bps,
                      canary_cohort_digest, canary_started_at, canary_ends_at,
                      predecessor_extension_row_id, latest_receipt_id, created_at, updated_at"#,
        )
        .bind(company_id)
        .bind(active.rollout_id)
        .bind(next_version)
        .bind(receipt_id)
        .bind(active.state_version)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| ExtensionRolloutError::Conflict("active rollout CAS lost".into()))?;
        let entry = rollout_entry(updated)?;
        append_event(
            &mut tx,
            &entry,
            Some(ExtensionRolloutStatus::Active),
            actor,
            reason,
        )
        .await?;
        Some(entry)
    } else {
        None
    };

    let next_version = target_row.state_version + 1;
    let receipt_id = append_receipt(
        &mut tx,
        company_id,
        target_row.rollout_id,
        &target_authority,
        ExtensionRolloutStatus::Active,
        next_version,
        actor,
        reason,
    )
    .await?;
    let updated = sqlx::query_as::<_, RolloutDbRow>(
        r#"UPDATE company_extension_tenant_rollouts
              SET status='active', state_version=$3, latest_receipt_id=$4,
                  canary_traffic_bps=NULL, canary_cohort_digest=NULL,
                  canary_started_at=NULL, canary_ends_at=NULL,
                  predecessor_extension_row_id=$5
            WHERE company_id=$1 AND rollout_id=$2 AND state_version=$6
        RETURNING rollout_id, company_id, extension_row_id, extension_id,
                  extension_version, status, state_version, admitted_manifest_hash,
                  admitted_generation_epoch, conformance_suite, conformance_digest,
                  conformance_passed_at, conformance_expires_at, canary_traffic_bps,
                  canary_cohort_digest, canary_started_at, canary_ends_at,
                  predecessor_extension_row_id, latest_receipt_id, created_at, updated_at"#,
    )
    .bind(company_id)
    .bind(target_row.rollout_id)
    .bind(next_version)
    .bind(receipt_id)
    .bind(active_row.map(|row| row.extension_row_id))
    .bind(target_row.state_version)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ExtensionRolloutError::Conflict("target rollout CAS lost".into()))?;
    let active = rollout_entry(updated)?;
    append_event(&mut tx, &active, Some(target_from), actor, reason).await?;
    tx.commit().await?;
    Ok(ExtensionPromotionResult { superseded, active })
}

/// Restore only the exact predecessor recorded by the current active row.
/// Both projections, receipts, and immutable events commit together.
pub async fn rollback_extension_version(
    pool: &PgPool,
    company_id: Uuid,
    current_active: ExtensionRolloutCas,
    expected_predecessor: ExtensionRolloutCas,
    actor: &str,
    reason: &str,
) -> Result<ExtensionRollbackResult, ExtensionRolloutError> {
    let now = Utc::now();
    validate_actor_reason(actor, reason)?;
    let mut tx = pool.begin().await?;
    let extension_id = rollout_identity(&mut tx, company_id, current_active.rollout_id).await?;
    let rows = lock_extension_rollouts_tx(&mut tx, company_id, &extension_id).await?;
    let current = rows
        .iter()
        .find(|row| row.rollout_id == current_active.rollout_id)
        .ok_or(ExtensionRolloutError::NotFound)?;
    if current.status != "active" || current.state_version != current_active.state_version {
        return Err(ExtensionRolloutError::Conflict(
            "current active rollout CAS mismatch".into(),
        ));
    }
    let predecessor_extension_row_id = current.predecessor_extension_row_id.ok_or_else(|| {
        ExtensionRolloutError::Conflict("current active rollout has no recorded predecessor".into())
    })?;
    let predecessor = rows
        .iter()
        .find(|row| row.rollout_id == expected_predecessor.rollout_id)
        .ok_or_else(|| ExtensionRolloutError::Conflict("predecessor rollout not found".into()))?;
    if predecessor.extension_row_id != predecessor_extension_row_id
        || predecessor.state_version != expected_predecessor.state_version
        || predecessor.status != "superseded"
    {
        return Err(ExtensionRolloutError::Conflict(
            "expected predecessor is not the exact recorded superseded version".into(),
        ));
    }
    let predecessor_authority =
        load_authority_tx(&mut tx, company_id, predecessor.extension_row_id).await?;
    require_current_authority(predecessor, &predecessor_authority, now)?;
    let current_authority =
        load_authority_tx(&mut tx, company_id, current.extension_row_id).await?;

    let current_next = current.state_version + 1;
    let current_receipt = append_receipt(
        &mut tx,
        company_id,
        current.rollout_id,
        &current_authority,
        ExtensionRolloutStatus::Superseded,
        current_next,
        actor,
        reason,
    )
    .await?;
    let current_updated = sqlx::query_as::<_, RolloutDbRow>(
        r#"UPDATE company_extension_tenant_rollouts
              SET status='superseded', state_version=$3, latest_receipt_id=$4
            WHERE company_id=$1 AND rollout_id=$2 AND state_version=$5
        RETURNING rollout_id, company_id, extension_row_id, extension_id,
                  extension_version, status, state_version, admitted_manifest_hash,
                  admitted_generation_epoch, conformance_suite, conformance_digest,
                  conformance_passed_at, conformance_expires_at, canary_traffic_bps,
                  canary_cohort_digest, canary_started_at, canary_ends_at,
                  predecessor_extension_row_id, latest_receipt_id, created_at, updated_at"#,
    )
    .bind(company_id)
    .bind(current.rollout_id)
    .bind(current_next)
    .bind(current_receipt)
    .bind(current.state_version)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ExtensionRolloutError::Conflict("active rollout CAS lost".into()))?;
    let superseded = rollout_entry(current_updated)?;
    append_event(
        &mut tx,
        &superseded,
        Some(ExtensionRolloutStatus::Active),
        actor,
        reason,
    )
    .await?;

    let predecessor_next = predecessor.state_version + 1;
    let predecessor_receipt = append_receipt(
        &mut tx,
        company_id,
        predecessor.rollout_id,
        &predecessor_authority,
        ExtensionRolloutStatus::Active,
        predecessor_next,
        actor,
        reason,
    )
    .await?;
    let predecessor_updated = sqlx::query_as::<_, RolloutDbRow>(
        r#"UPDATE company_extension_tenant_rollouts
              SET status='active', state_version=$3, latest_receipt_id=$4
            WHERE company_id=$1 AND rollout_id=$2 AND state_version=$5
        RETURNING rollout_id, company_id, extension_row_id, extension_id,
                  extension_version, status, state_version, admitted_manifest_hash,
                  admitted_generation_epoch, conformance_suite, conformance_digest,
                  conformance_passed_at, conformance_expires_at, canary_traffic_bps,
                  canary_cohort_digest, canary_started_at, canary_ends_at,
                  predecessor_extension_row_id, latest_receipt_id, created_at, updated_at"#,
    )
    .bind(company_id)
    .bind(predecessor.rollout_id)
    .bind(predecessor_next)
    .bind(predecessor_receipt)
    .bind(predecessor.state_version)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ExtensionRolloutError::Conflict("predecessor rollout CAS lost".into()))?;
    let restored = rollout_entry(predecessor_updated)?;
    append_event(
        &mut tx,
        &restored,
        Some(ExtensionRolloutStatus::Superseded),
        actor,
        reason,
    )
    .await?;
    tx.commit().await?;
    Ok(ExtensionRollbackResult {
        superseded,
        restored,
    })
}

fn validate_cohort_key(cohort_key: &str) -> Result<(), ExtensionRolloutError> {
    if cohort_key.trim().is_empty() || cohort_key.chars().count() > 1024 {
        return Err(ExtensionRolloutError::Invalid(
            "cohort key must contain 1..=1024 Unicode scalar values".into(),
        ));
    }
    Ok(())
}

fn canary_cohort_admitted(
    company_id: Uuid,
    extension_id: &str,
    cohort_key: &str,
    policy: &ExtensionCanaryPolicy,
) -> bool {
    let encoded = serde_json::to_vec(&json!([
        "hsm.extension.canary_cohort.v1",
        company_id,
        extension_id,
        cohort_key,
        policy.cohort_digest
    ]))
    .expect("canary cohort tuple serializes");
    let digest = Sha256::digest(encoded);
    let bucket =
        u64::from_be_bytes(digest[..8].try_into().expect("sha256 prefix is 8 bytes")) % 10_000;
    bucket < u64::from(policy.traffic_bps as u32)
}

/// Project only currently authoritative tenant-enabled providers. Registry
/// trust, admitted hash/generation, conformance expiry, and the canary window
/// are re-read in one query; stale rollout rows never become enabled facts.
pub async fn project_authoritative_provider_candidates(
    pool: &PgPool,
    company_id: Uuid,
    cohort_key: &str,
    capability: &str,
    resolved_at: DateTime<Utc>,
) -> Result<Vec<ExtensionProviderProjection>, ExtensionRolloutError> {
    validate_cohort_key(cohort_key)?;
    let operational_candidates = super::extension_provider_authority::project_provider_candidates(
        pool, company_id, capability,
    )
    .await
    .map_err(|error| ExtensionRolloutError::Invalid(error.to_string()))?;
    let rows = sqlx::query_as::<_, RolloutDbRow>(
        r#"SELECT rollout.rollout_id, rollout.company_id, rollout.extension_row_id,
                  rollout.extension_id, rollout.extension_version, rollout.status,
                  rollout.state_version, rollout.admitted_manifest_hash,
                  rollout.admitted_generation_epoch, rollout.conformance_suite,
                  rollout.conformance_digest, rollout.conformance_passed_at,
                  rollout.conformance_expires_at, rollout.canary_traffic_bps,
                  rollout.canary_cohort_digest, rollout.canary_started_at,
                  rollout.canary_ends_at, rollout.predecessor_extension_row_id,
                  rollout.latest_receipt_id, rollout.created_at, rollout.updated_at
             FROM company_extension_tenant_rollouts rollout
             JOIN company_extensions authority
               ON authority.company_id=rollout.company_id
              AND authority.id=rollout.extension_row_id
              AND authority.extension_id=rollout.extension_id
              AND authority.version=rollout.extension_version
              AND authority.manifest_hash=rollout.admitted_manifest_hash
              AND authority.generation_epoch=rollout.admitted_generation_epoch
              AND authority.status='trusted'
            WHERE rollout.company_id=$1
              AND rollout.status IN ('active','canary')
              AND rollout.conformance_passed_at <= $2
              AND rollout.conformance_expires_at > $2
              AND NOT EXISTS (
                    SELECT 1
                      FROM company_extension_kill_switches kill_switch
                     WHERE kill_switch.active = TRUE
                       AND (
                            kill_switch.scope = 'global'
                         OR (kill_switch.scope = 'company'
                             AND kill_switch.company_id = rollout.company_id)
                         OR (kill_switch.scope = 'extension'
                             AND kill_switch.company_id = rollout.company_id
                             AND kill_switch.extension_id = rollout.extension_id)
                         OR (kill_switch.scope = 'version'
                             AND kill_switch.company_id = rollout.company_id
                             AND kill_switch.extension_id = rollout.extension_id
                             AND kill_switch.version = rollout.extension_version)
                       )
                  )
              AND (rollout.status <> 'canary' OR (
                    rollout.canary_started_at <= $2 AND rollout.canary_ends_at > $2
                  ))
            ORDER BY rollout.extension_id, rollout.extension_version, rollout.rollout_id"#,
    )
    .bind(company_id)
    .bind(resolved_at)
    .fetch_all(pool)
    .await?;

    let mut projections = Vec::new();
    for row in rows {
        let entry = rollout_entry(row)?;
        if entry.status == ExtensionRolloutStatus::Canary
            && !canary_cohort_admitted(
                company_id,
                &entry.extension_id,
                cohort_key,
                entry
                    .canary
                    .as_ref()
                    .expect("database enforces canary shape"),
            )
        {
            continue;
        }
        if let Some((_, mut candidate)) = operational_candidates
            .iter()
            .find(|(extension_row_id, candidate)| {
                *extension_row_id == entry.extension_row_id
                    && candidate.extension_id == entry.extension_id
                    && candidate.extension_version == entry.extension_version
            })
            .cloned()
        {
            candidate.admission_status = ProviderAdmissionStatus::Trusted;
            candidate.tenant_enabled = true;
            projections.push(ExtensionProviderProjection {
                rollout_id: entry.rollout_id,
                extension_row_id: entry.extension_row_id,
                rollout_status: entry.status,
                rollout_state_version: entry.state_version,
                manifest_hash: entry.admitted_manifest_hash,
                generation_epoch: entry.admitted_generation_epoch,
                conformance_digest: entry.conformance.digest,
                candidate,
            });
        }
    }
    Ok(projections)
}

/// Resolve from the authoritative projection and durably record the complete
/// deterministic decision before any later capability-token mint. Token mint
/// remains a separate authority boundary and must re-read rollout state.
pub async fn resolve_tenant_extension_provider(
    pool: &PgPool,
    intent: super::extension_provider_authority::ExtensionProviderResolutionIntent,
    cohort_key: &str,
    actor: &str,
) -> Result<RecordedProviderResolution, ExtensionRolloutError> {
    validate_actor_reason(actor, "provider resolution")?;
    let resolved_at = Utc::now();
    let policy = super::extension_provider_authority::load_provider_policy(
        pool,
        intent.company_id,
        &intent.capability,
    )
    .await
    .map_err(|error| ExtensionRolloutError::Invalid(error.to_string()))?;
    let projections = project_authoritative_provider_candidates(
        pool,
        intent.company_id,
        cohort_key,
        &intent.capability,
        resolved_at,
    )
    .await?;
    let request = ProviderResolutionRequest {
        schema:
            hsm_api_contract::extension_provider_resolution::EXTENSION_PROVIDER_RESOLUTION_SCHEMA
                .into(),
        company_id: intent.company_id,
        capability: intent.capability,
        effect: intent.effect,
        resource: intent.resource,
        resolved_at,
        policy_digest: policy.policy_digest,
        constraints: policy.constraints,
        candidates: projections
            .iter()
            .map(|projection| projection.candidate.clone())
            .collect(),
    };
    let resolution = resolve_extension_provider(&request).map_err(|error| {
        ExtensionRolloutError::Invalid(format!("provider resolution contract rejected: {error}"))
    })?;
    let receipt_id = sqlx::query_scalar(
        r#"INSERT INTO governance_events
               (company_id, actor, origin, action, subject_type, subject_id, payload)
           VALUES ($1,$2,'system','extension_provider_resolution',
                   'extension_capability',$3,$4)
           RETURNING id"#,
    )
    .bind(request.company_id)
    .bind(actor)
    .bind(&request.capability)
    .bind(json!({
        "schema": "hsm.company_os.extension_provider_resolution_receipt.v1",
        "request": request,
        "authoritativeProjections": projections,
        "resolution": resolution,
    }))
    .fetch_one(pool)
    .await?;
    Ok(RecordedProviderResolution {
        receipt_id,
        resolution,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;
    use hsm_api_contract::extension::{
        CapabilityGrant, EffectClass, ExtensionFeatureSet, ExtensionResourceScope,
    };
    use hsm_api_contract::extension_provider_resolution::{
        ProviderConstraints, ProviderFeature, ProviderHealthStatus,
    };
    use serde_json::json;

    use super::super::extension_provider_authority::{
        ExtensionProviderAuthorityInput, ExtensionProviderResolutionIntent,
        record_provider_authority, record_provider_policy,
    };
    use super::super::extension_trust::{
        CapabilityTokenContext, ExtensionRow, ProviderResolutionAuthority, canonical_manifest_hash,
        grant_capabilities, mint_tenant_capability_token, register_extension, transition_extension,
        verify_capability_token,
    };

    async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar("INSERT INTO companies (slug, display_name) VALUES ($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .expect("seed company")
    }

    async fn seed_trusted_version(pool: &PgPool, company_id: Uuid, version: &str) -> ExtensionRow {
        let manifest = json!({
            "extension_id": "provider.crm",
            "version": version,
            "publisher": "test",
            "capabilities": ["crm.customer.read"],
            "provenance": {"repository": "test"}
        });
        let hash = canonical_manifest_hash(&manifest);
        assert!(hash.starts_with("sha256:"));
        let row = register_extension(pool, company_id, &manifest, &hash, false, &[])
            .await
            .expect("register extension");
        transition_extension(pool, company_id, row.id, "reviewed", None)
            .await
            .expect("review extension");
        transition_extension(pool, company_id, row.id, "trusted", Some("test-operator"))
            .await
            .expect("trust extension")
    }

    fn evidence() -> ExtensionConformanceEvidence {
        let now = Utc::now();
        ExtensionConformanceEvidence {
            suite: "hsm.extension.conformance.v1".into(),
            digest: format!("sha256:{}", "c".repeat(64)),
            passed_at: now - Duration::minutes(1),
            expires_at: now + Duration::hours(1),
        }
    }

    async fn seed_universal_provider(pool: &PgPool, company_id: Uuid) -> ExtensionRow {
        let manifest = json!({
            "apiVersion": "hsm.extension.manifest.v1",
            "kind": "Extension",
            "metadata": {
                "id": "acme.salesforce",
                "version": "2.1.0",
                "publisher": "acme",
                "digest": format!("sha256:{}", "a".repeat(64))
            },
            "spec": {
                "type": "connector",
                "protocol": "https",
                "entrypoint": "https://connector.example.com/hsm",
                "capabilities": [{
                    "id": "crm.customer.read",
                    "effect": "read_only",
                    "idempotencyRequired": false,
                    "verificationRequired": false
                }],
                "permissions": {
                    "network": ["api.salesforce.com"],
                    "secrets": ["salesforce.oauth"],
                    "companyScopes": ["customer:read"]
                },
                "governance": {
                    "dryRun": true,
                    "humanApproval": "policy_controlled",
                    "idempotency": "required",
                    "verification": "required",
                    "receipts": true
                }
            }
        });
        let hash = canonical_manifest_hash(&manifest);
        let row = register_extension(pool, company_id, &manifest, &hash, false, &[])
            .await
            .expect("register universal provider");
        grant_capabilities(pool, company_id, row.id, &["crm.customer.read"])
            .await
            .expect("grant provider capability");
        transition_extension(pool, company_id, row.id, "reviewed", None)
            .await
            .expect("review provider");
        transition_extension(pool, company_id, row.id, "trusted", Some("test-operator"))
            .await
            .expect("trust provider")
    }

    fn operational_authority(now: DateTime<Utc>) -> ExtensionProviderAuthorityInput {
        ExtensionProviderAuthorityInput {
            effect: EffectClass::ReadOnly,
            resource_scopes: vec![ExtensionResourceScope::Tenant {
                resource_type: "crm.customer".into(),
            }],
            residency: "ca-central-1".into(),
            health_status: ProviderHealthStatus::Healthy,
            health_observed_at: now - Duration::seconds(1),
            negotiated_features: ExtensionFeatureSet {
                idempotency: true,
                ..ExtensionFeatureSet::default()
            },
            policy_denials: Vec::new(),
            tenant_preference_rank: 1,
            quality_millis: 900,
            estimated_cost_microunits: 100,
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn admission_canary_promotion_and_exact_rollback_are_atomic(pool: PgPool) {
        let company_id = seed_company(&pool, "rollout-lifecycle").await;
        let v1 = seed_trusted_version(&pool, company_id, "1.0.0").await;
        let v2 = seed_trusted_version(&pool, company_id, "2.0.0").await;
        let admitted_v1 =
            admit_extension_version(&pool, company_id, v1.id, evidence(), "test", "admit v1")
                .await
                .expect("admit v1");
        let active_v1 = promote_extension_version(
            &pool,
            company_id,
            ExtensionRolloutCas {
                rollout_id: admitted_v1.rollout_id,
                state_version: admitted_v1.state_version,
            },
            None,
            "test",
            "activate v1",
        )
        .await
        .expect("activate v1")
        .active;

        let admitted_v2 =
            admit_extension_version(&pool, company_id, v2.id, evidence(), "test", "admit v2")
                .await
                .expect("admit v2");
        let now = Utc::now();
        let canary_v2 = start_extension_canary(
            &pool,
            company_id,
            admitted_v2.rollout_id,
            admitted_v2.state_version,
            ExtensionCanaryPolicy {
                traffic_bps: 500,
                cohort_digest: format!("sha256:{}", "d".repeat(64)),
                started_at: now - Duration::seconds(1),
                ends_at: now + Duration::minutes(30),
            },
            "test",
            "canary v2",
        )
        .await
        .expect("start canary");
        let promoted = promote_extension_version(
            &pool,
            company_id,
            ExtensionRolloutCas {
                rollout_id: canary_v2.rollout_id,
                state_version: canary_v2.state_version,
            },
            Some(ExtensionRolloutCas {
                rollout_id: active_v1.rollout_id,
                state_version: active_v1.state_version,
            }),
            "test",
            "promote v2",
        )
        .await
        .expect("promote v2");
        assert_eq!(promoted.active.predecessor_extension_row_id, Some(v1.id));
        let superseded_v1 = promoted.superseded.expect("v1 superseded");

        let rolled_back = rollback_extension_version(
            &pool,
            company_id,
            ExtensionRolloutCas {
                rollout_id: promoted.active.rollout_id,
                state_version: promoted.active.state_version,
            },
            ExtensionRolloutCas {
                rollout_id: superseded_v1.rollout_id,
                state_version: superseded_v1.state_version,
            },
            "test",
            "rollback v2",
        )
        .await
        .expect("rollback exact predecessor");
        assert_eq!(rolled_back.restored.extension_row_id, v1.id);
        assert_eq!(rolled_back.restored.status, ExtensionRolloutStatus::Active);
        assert_eq!(rolled_back.superseded.extension_row_id, v2.id);

        let mismatches: i64 = sqlx::query_scalar(
            r#"SELECT count(*)
                 FROM company_extension_tenant_rollouts rollout
                WHERE rollout.company_id=$1 AND NOT EXISTS (
                      SELECT 1 FROM company_extension_tenant_rollout_events event
                       WHERE event.company_id=rollout.company_id
                         AND event.rollout_id=rollout.rollout_id
                         AND event.sequence=rollout.state_version
                         AND event.to_status=rollout.status
                         AND event.receipt_id=rollout.latest_receipt_id
                )"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("projection/event agreement");
        assert_eq!(mismatches, 0);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn concurrent_promotions_have_exactly_one_cas_winner(pool: PgPool) {
        let company_id = seed_company(&pool, "rollout-concurrency").await;
        let v1 = seed_trusted_version(&pool, company_id, "1.0.0").await;
        let v2 = seed_trusted_version(&pool, company_id, "2.0.0").await;
        let v3 = seed_trusted_version(&pool, company_id, "3.0.0").await;
        let r1 = admit_extension_version(&pool, company_id, v1.id, evidence(), "test", "v1")
            .await
            .expect("admit v1");
        let active = promote_extension_version(
            &pool,
            company_id,
            ExtensionRolloutCas {
                rollout_id: r1.rollout_id,
                state_version: r1.state_version,
            },
            None,
            "test",
            "activate v1",
        )
        .await
        .expect("activate v1")
        .active;
        let r2 = admit_extension_version(&pool, company_id, v2.id, evidence(), "test", "v2")
            .await
            .expect("admit v2");
        let r3 = admit_extension_version(&pool, company_id, v3.id, evidence(), "test", "v3")
            .await
            .expect("admit v3");
        let expected_active = Some(ExtensionRolloutCas {
            rollout_id: active.rollout_id,
            state_version: active.state_version,
        });
        let pool_left = pool.clone();
        let left = tokio::spawn(async move {
            promote_extension_version(
                &pool_left,
                company_id,
                ExtensionRolloutCas {
                    rollout_id: r2.rollout_id,
                    state_version: r2.state_version,
                },
                expected_active,
                "test-left",
                "concurrent promotion",
            )
            .await
        });
        let pool_right = pool.clone();
        let right = tokio::spawn(async move {
            promote_extension_version(
                &pool_right,
                company_id,
                ExtensionRolloutCas {
                    rollout_id: r3.rollout_id,
                    state_version: r3.state_version,
                },
                expected_active,
                "test-right",
                "concurrent promotion",
            )
            .await
        });
        let outcomes = [
            left.await.expect("left join"),
            right.await.expect("right join"),
        ];
        assert_eq!(outcomes.iter().filter(|outcome| outcome.is_ok()).count(), 1);
        assert_eq!(
            outcomes
                .iter()
                .filter(|outcome| matches!(outcome, Err(ExtensionRolloutError::Conflict(_))))
                .count(),
            1
        );
        let active_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_extension_tenant_rollouts WHERE company_id=$1 AND extension_id='provider.crm' AND status='active'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("count active");
        assert_eq!(active_count, 1);
    }

    async fn seed_promoted_pair(
        pool: &PgPool,
        company_id: Uuid,
    ) -> (ExtensionRolloutEntry, ExtensionRolloutEntry) {
        let v1 = seed_trusted_version(pool, company_id, "1.0.0").await;
        let v2 = seed_trusted_version(pool, company_id, "2.0.0").await;
        let admitted_v1 =
            admit_extension_version(pool, company_id, v1.id, evidence(), "test", "v1")
                .await
                .expect("admit v1");
        let active_v1 = promote_extension_version(
            pool,
            company_id,
            ExtensionRolloutCas {
                rollout_id: admitted_v1.rollout_id,
                state_version: admitted_v1.state_version,
            },
            None,
            "test",
            "activate v1",
        )
        .await
        .expect("activate v1")
        .active;
        let admitted_v2 =
            admit_extension_version(pool, company_id, v2.id, evidence(), "test", "v2")
                .await
                .expect("admit v2");
        let promoted = promote_extension_version(
            pool,
            company_id,
            ExtensionRolloutCas {
                rollout_id: admitted_v2.rollout_id,
                state_version: admitted_v2.state_version,
            },
            Some(ExtensionRolloutCas {
                rollout_id: active_v1.rollout_id,
                state_version: active_v1.state_version,
            }),
            "test",
            "promote v2",
        )
        .await
        .expect("promote v2");
        (promoted.active, promoted.superseded.expect("v1 superseded"))
    }

    async fn assert_event_agreement(pool: &PgPool, company_id: Uuid) {
        let mismatches: i64 = sqlx::query_scalar(
            r#"SELECT count(*)
                 FROM company_extension_tenant_rollouts rollout
                WHERE rollout.company_id=$1 AND NOT EXISTS (
                      SELECT 1 FROM company_extension_tenant_rollout_events event
                       WHERE event.company_id=rollout.company_id
                         AND event.rollout_id=rollout.rollout_id
                         AND event.sequence=rollout.state_version
                         AND event.to_status=rollout.status
                         AND event.receipt_id=rollout.latest_receipt_id
                )"#,
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("projection and event agreement");
        assert_eq!(mismatches, 0);
    }

    async fn assert_single_active_and_event_agreement(pool: &PgPool, company_id: Uuid) {
        let active_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_extension_tenant_rollouts WHERE company_id=$1 AND extension_id='provider.crm' AND status='active'",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("count active rollout");
        assert_eq!(active_count, 1);
        assert_event_agreement(pool, company_id).await;
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn concurrent_double_rollback_has_exactly_one_cas_winner(pool: PgPool) {
        let company_id = seed_company(&pool, "rollout-double-rollback").await;
        let (active, predecessor) = seed_promoted_pair(&pool, company_id).await;
        let current = ExtensionRolloutCas {
            rollout_id: active.rollout_id,
            state_version: active.state_version,
        };
        let expected_predecessor = ExtensionRolloutCas {
            rollout_id: predecessor.rollout_id,
            state_version: predecessor.state_version,
        };
        let pool_left = pool.clone();
        let left = tokio::spawn(async move {
            rollback_extension_version(
                &pool_left,
                company_id,
                current,
                expected_predecessor,
                "rollback-left",
                "concurrent rollback",
            )
            .await
        });
        let pool_right = pool.clone();
        let right = tokio::spawn(async move {
            rollback_extension_version(
                &pool_right,
                company_id,
                current,
                expected_predecessor,
                "rollback-right",
                "concurrent rollback",
            )
            .await
        });
        let outcomes = [
            left.await.expect("left rollback join"),
            right.await.expect("right rollback join"),
        ];
        assert_eq!(outcomes.iter().filter(|outcome| outcome.is_ok()).count(), 1);
        assert_eq!(
            outcomes
                .iter()
                .filter(|outcome| matches!(outcome, Err(ExtensionRolloutError::Conflict(_))))
                .count(),
            1
        );
        assert_single_active_and_event_agreement(&pool, company_id).await;
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn concurrent_rollback_and_promotion_serialize_without_partial_state(pool: PgPool) {
        let company_id = seed_company(&pool, "rollout-rollback-promotion").await;
        let (active, predecessor) = seed_promoted_pair(&pool, company_id).await;
        let v3 = seed_trusted_version(&pool, company_id, "3.0.0").await;
        let admitted_v3 =
            admit_extension_version(&pool, company_id, v3.id, evidence(), "test", "v3")
                .await
                .expect("admit v3");
        let current = ExtensionRolloutCas {
            rollout_id: active.rollout_id,
            state_version: active.state_version,
        };
        let expected_predecessor = ExtensionRolloutCas {
            rollout_id: predecessor.rollout_id,
            state_version: predecessor.state_version,
        };
        let target_v3 = ExtensionRolloutCas {
            rollout_id: admitted_v3.rollout_id,
            state_version: admitted_v3.state_version,
        };
        let rollback_pool = pool.clone();
        let rollback = tokio::spawn(async move {
            rollback_extension_version(
                &rollback_pool,
                company_id,
                current,
                expected_predecessor,
                "rollback-racer",
                "rollback versus promotion",
            )
            .await
            .map(|_| ())
        });
        let promotion_pool = pool.clone();
        let promotion = tokio::spawn(async move {
            promote_extension_version(
                &promotion_pool,
                company_id,
                target_v3,
                Some(current),
                "promotion-racer",
                "promotion versus rollback",
            )
            .await
            .map(|_| ())
        });
        let outcomes = [
            rollback.await.expect("rollback racer join"),
            promotion.await.expect("promotion racer join"),
        ];
        assert_eq!(outcomes.iter().filter(|outcome| outcome.is_ok()).count(), 1);
        assert_eq!(
            outcomes
                .iter()
                .filter(|outcome| matches!(outcome, Err(ExtensionRolloutError::Conflict(_))))
                .count(),
            1
        );
        assert_single_active_and_event_agreement(&pool, company_id).await;
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn concurrent_readmission_has_one_cas_winner_and_exact_evidence(pool: PgPool) {
        let company_id = seed_company(&pool, "rollout-readmission-race").await;
        let provider = seed_trusted_version(&pool, company_id, "1.0.0").await;
        let admitted = admit_extension_version(
            &pool,
            company_id,
            provider.id,
            evidence(),
            "test",
            "admit provider",
        )
        .await
        .expect("admit provider");
        let quarantined = quarantine_extension_version(
            &pool,
            company_id,
            admitted.rollout_id,
            admitted.state_version,
            "test",
            "quarantine provider",
        )
        .await
        .expect("quarantine provider");
        let left_pool = pool.clone();
        let left = tokio::spawn(async move {
            readmit_extension_version(
                &left_pool,
                company_id,
                quarantined.rollout_id,
                quarantined.state_version,
                evidence(),
                "readmit-left",
                "concurrent readmission",
            )
            .await
        });
        let right_pool = pool.clone();
        let right = tokio::spawn(async move {
            readmit_extension_version(
                &right_pool,
                company_id,
                quarantined.rollout_id,
                quarantined.state_version,
                evidence(),
                "readmit-right",
                "concurrent readmission",
            )
            .await
        });
        let outcomes = [
            left.await.expect("left readmission join"),
            right.await.expect("right readmission join"),
        ];
        assert_eq!(outcomes.iter().filter(|outcome| outcome.is_ok()).count(), 1);
        assert_eq!(
            outcomes
                .iter()
                .filter(|outcome| matches!(outcome, Err(ExtensionRolloutError::Conflict(_))))
                .count(),
            1
        );
        assert_event_agreement(&pool, company_id).await;
    }

    async fn seed_projectable_provider(
        pool: &PgPool,
        company_id: Uuid,
        evidence: ExtensionConformanceEvidence,
    ) -> (ExtensionRow, ExtensionRolloutEntry) {
        let provider = seed_universal_provider(pool, company_id).await;
        let admitted = admit_extension_version(
            pool,
            company_id,
            provider.id,
            evidence,
            "test",
            "admit provider",
        )
        .await
        .expect("admit provider");
        record_provider_authority(
            pool,
            company_id,
            provider.id,
            "crm.customer.read",
            operational_authority(Utc::now()),
            None,
            "test",
            "seed authoritative provider facts",
        )
        .await
        .expect("record authoritative provider facts");
        (provider, admitted)
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn projection_fails_closed_after_trust_drift_and_global_kill_switch(pool: PgPool) {
        let company_id = seed_company(&pool, "rollout-authority-drift").await;
        let (provider, admitted) = seed_projectable_provider(&pool, company_id, evidence()).await;
        let active = promote_extension_version(
            &pool,
            company_id,
            ExtensionRolloutCas {
                rollout_id: admitted.rollout_id,
                state_version: admitted.state_version,
            },
            None,
            "test",
            "activate provider",
        )
        .await
        .expect("activate provider")
        .active;
        assert_eq!(
            project_authoritative_provider_candidates(
                &pool,
                company_id,
                "customer-1",
                "crm.customer.read",
                Utc::now(),
            )
            .await
            .expect("project provider")
            .len(),
            1
        );

        let kill_switch_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_extension_kill_switches (scope, reason) VALUES ('global', 'adversarial test') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("activate global kill switch");
        assert!(
            project_authoritative_provider_candidates(
                &pool,
                company_id,
                "customer-1",
                "crm.customer.read",
                Utc::now(),
            )
            .await
            .expect("kill-switched projection")
            .is_empty()
        );
        sqlx::query("UPDATE company_extension_kill_switches SET active=FALSE WHERE id=$1")
            .bind(kill_switch_id)
            .execute(&pool)
            .await
            .expect("deactivate global kill switch");

        transition_extension(&pool, company_id, provider.id, "quarantined", None)
            .await
            .expect("quarantine canonical provider authority");
        assert!(
            project_authoritative_provider_candidates(
                &pool,
                company_id,
                "customer-1",
                "crm.customer.read",
                Utc::now(),
            )
            .await
            .expect("stale generation projection")
            .is_empty()
        );
        assert_eq!(active.status, ExtensionRolloutStatus::Active);
        assert_event_agreement(&pool, company_id).await;
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn canary_projection_obeys_exact_window_cohort_and_conformance_boundaries(pool: PgPool) {
        let company_id = seed_company(&pool, "rollout-canary-boundaries").await;
        let now = Utc::now();
        let conformance = ExtensionConformanceEvidence {
            suite: "hsm.extension.conformance.v1".into(),
            digest: format!("sha256:{}", "c".repeat(64)),
            passed_at: now - Duration::minutes(1),
            expires_at: now + Duration::minutes(30),
        };
        let (_, admitted) = seed_projectable_provider(&pool, company_id, conformance.clone()).await;
        let policy = ExtensionCanaryPolicy {
            traffic_bps: 5_000,
            cohort_digest: format!("sha256:{}", "d".repeat(64)),
            started_at: now,
            ends_at: now + Duration::minutes(10),
        };
        let canary = start_extension_canary(
            &pool,
            company_id,
            admitted.rollout_id,
            admitted.state_version,
            policy.clone(),
            "test",
            "start canary",
        )
        .await
        .expect("start canary");
        let admitted_key = (0..10_000)
            .map(|index| format!("cohort-{index}"))
            .find(|key| canary_cohort_admitted(company_id, &canary.extension_id, key, &policy))
            .expect("find admitted deterministic cohort");
        let rejected_key = (0..10_000)
            .map(|index| format!("cohort-{index}"))
            .find(|key| !canary_cohort_admitted(company_id, &canary.extension_id, key, &policy))
            .expect("find rejected deterministic cohort");

        assert_eq!(
            project_authoritative_provider_candidates(
                &pool,
                company_id,
                &admitted_key,
                "crm.customer.read",
                policy.started_at,
            )
            .await
            .expect("project at inclusive canary start")
            .len(),
            1
        );
        assert!(
            project_authoritative_provider_candidates(
                &pool,
                company_id,
                &rejected_key,
                "crm.customer.read",
                policy.started_at,
            )
            .await
            .expect("project rejected cohort")
            .is_empty()
        );
        assert!(
            project_authoritative_provider_candidates(
                &pool,
                company_id,
                &admitted_key,
                "crm.customer.read",
                policy.ends_at,
            )
            .await
            .expect("project at exclusive canary end")
            .is_empty()
        );
        assert!(
            project_authoritative_provider_candidates(
                &pool,
                company_id,
                &admitted_key,
                "crm.customer.read",
                conformance.expires_at,
            )
            .await
            .expect("project at exclusive conformance expiry")
            .is_empty()
        );
        assert_event_agreement(&pool, company_id).await;
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn resolution_receipt_is_bound_to_live_rollout_before_token_mint(pool: PgPool) {
        let company_id = seed_company(&pool, "rollout-routing-token").await;
        let provider = seed_universal_provider(&pool, company_id).await;
        let admitted = admit_extension_version(
            &pool,
            company_id,
            provider.id,
            evidence(),
            "test",
            "admit provider",
        )
        .await
        .expect("admit provider");
        let active = promote_extension_version(
            &pool,
            company_id,
            ExtensionRolloutCas {
                rollout_id: admitted.rollout_id,
                state_version: admitted.state_version,
            },
            None,
            "test",
            "activate provider",
        )
        .await
        .expect("activate provider")
        .active;
        let now = Utc::now();
        let constraints = ProviderConstraints {
            allowed_residencies: vec!["ca-central-1".into()],
            accepted_health: vec![ProviderHealthStatus::Healthy],
            max_health_age_seconds: 60,
            required_features: vec![ProviderFeature::Idempotency],
            max_estimated_cost_microunits: Some(500),
            minimum_quality_millis: Some(700),
        };
        let policy = record_provider_policy(
            &pool,
            company_id,
            "crm.customer.read",
            constraints,
            None,
            "test",
            "seed provider resolution policy",
        )
        .await
        .expect("record authoritative provider policy");
        record_provider_authority(
            &pool,
            company_id,
            provider.id,
            "crm.customer.read",
            operational_authority(now),
            None,
            "test",
            "seed negotiated health, residency, cost, and quality",
        )
        .await
        .expect("record authoritative provider facts");
        let intent = ExtensionProviderResolutionIntent {
            company_id,
            capability: "crm.customer.read".into(),
            effect: EffectClass::ReadOnly,
            resource: ExtensionResourceScope::Exact {
                resource_type: "crm.customer".into(),
                resource_id: "customer-1".into(),
            },
        };
        let recorded = resolve_tenant_extension_provider(&pool, intent, "customer-1", "test")
            .await
            .expect("resolve provider");
        assert_eq!(recorded.resolution.policy_digest, policy.policy_digest);
        assert_eq!(
            recorded
                .resolution
                .selected
                .as_ref()
                .expect("selected provider")
                .extension_id,
            "acme.salesforce"
        );
        let context = CapabilityTokenContext {
            company_id,
            principal_id: Uuid::new_v4(),
            task_id: None,
            run_id: None,
        };
        let grants = [CapabilityGrant {
            capability: "crm.customer.read".into(),
            effect: EffectClass::ReadOnly,
            resources: vec![ExtensionResourceScope::Exact {
                resource_type: "crm.customer".into(),
                resource_id: "customer-1".into(),
            }],
        }];
        let selection = ProviderResolutionAuthority {
            resolution_receipt_id: recorded.receipt_id,
            rollout_id: active.rollout_id,
            rollout_state_version: active.state_version,
        };
        let token = mint_tenant_capability_token(
            &pool,
            provider.id,
            context,
            &grants,
            Duration::minutes(1),
            selection,
        )
        .await
        .expect("fresh selected rollout mints token");
        verify_capability_token(&pool, context, &token, Utc::now())
            .await
            .expect("fresh tenant token verifies");
        let mismatched_grants = [CapabilityGrant {
            capability: "crm.customer.read".into(),
            effect: EffectClass::ReadOnly,
            resources: vec![ExtensionResourceScope::Invocation],
        }];
        assert!(
            mint_tenant_capability_token(
                &pool,
                provider.id,
                context,
                &mismatched_grants,
                Duration::minutes(1),
                selection,
            )
            .await
            .is_err()
        );

        quarantine_extension_version(
            &pool,
            company_id,
            active.rollout_id,
            active.state_version,
            "test",
            "quarantine provider",
        )
        .await
        .expect("quarantine provider");
        assert!(
            verify_capability_token(&pool, context, &token, Utc::now())
                .await
                .is_err()
        );
        assert!(
            mint_tenant_capability_token(
                &pool,
                provider.id,
                context,
                &grants,
                Duration::minutes(1),
                selection,
            )
            .await
            .is_err()
        );
    }

    #[test]
    fn canary_boundaries_and_expired_evidence_fail_closed() {
        let now = Utc::now();
        for traffic_bps in [0, 10_000] {
            assert!(
                validate_canary(
                    &ExtensionCanaryPolicy {
                        traffic_bps,
                        cohort_digest: format!("sha256:{}", "d".repeat(64)),
                        started_at: now - Duration::seconds(1),
                        ends_at: now + Duration::minutes(1),
                    },
                    now,
                )
                .is_err()
            );
        }
        let expired = ExtensionConformanceEvidence {
            suite: "suite.v1".into(),
            digest: format!("sha256:{}", "e".repeat(64)),
            passed_at: now - Duration::minutes(2),
            expires_at: now - Duration::minutes(1),
        };
        assert!(validate_evidence(&expired, now).is_err());
    }
}
