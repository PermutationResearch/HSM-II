//! Host-owned operational authority for extension provider resolution.
//!
//! Resolution callers provide intent, never provider facts. Negotiation,
//! health probes, policy administration, pricing, and quality evaluation are
//! meant to write their observations here through receipt-bound CAS
//! mutations. The rollout resolver projects only these tenant-scoped rows.
//!
//! Wiring status: `record_provider_policy` and `record_provider_authority`
//! have no production caller yet (only `extension_rollout` tests call them),
//! so no shipped route, probe, or job populates these tables.

use chrono::{DateTime, Utc};
use hsm_api_contract::extension::{
    EffectClass, ExtensionFeatureSet, ExtensionManifest, ExtensionResourceScope,
};
use hsm_api_contract::extension_provider_resolution::{
    ExtensionProviderCandidate, ProviderAdmissionStatus, ProviderConstraints, ProviderHealthStatus,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use sqlx::{FromRow, PgPool, Postgres, Transaction};
use uuid::Uuid;

const MAX_ACTOR_BYTES: usize = 256;
const MAX_REASON_BYTES: usize = 2048;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionProviderResolutionIntent {
    pub company_id: Uuid,
    pub capability: String,
    pub effect: EffectClass,
    pub resource: ExtensionResourceScope,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionProviderPolicyEntry {
    pub company_id: Uuid,
    pub capability: String,
    pub state_version: i64,
    pub constraints: ProviderConstraints,
    pub policy_digest: String,
    pub latest_receipt_id: Uuid,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionProviderAuthorityInput {
    pub effect: EffectClass,
    pub resource_scopes: Vec<ExtensionResourceScope>,
    pub residency: String,
    pub health_status: ProviderHealthStatus,
    pub health_observed_at: DateTime<Utc>,
    pub negotiated_features: ExtensionFeatureSet,
    #[serde(default)]
    pub policy_denials: Vec<String>,
    pub tenant_preference_rank: u32,
    pub quality_millis: u16,
    pub estimated_cost_microunits: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionProviderAuthorityEntry {
    pub company_id: Uuid,
    pub extension_row_id: Uuid,
    pub capability: String,
    pub state_version: i64,
    pub authority: ExtensionProviderAuthorityInput,
    pub latest_receipt_id: Uuid,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug)]
pub enum ExtensionProviderAuthorityError {
    Db(sqlx::Error),
    Invalid(String),
    Conflict(String),
    NotFound,
}

impl std::fmt::Display for ExtensionProviderAuthorityError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Db(error) => write!(
                formatter,
                "extension provider authority database error: {error}"
            ),
            Self::Invalid(message) => {
                write!(formatter, "invalid extension provider authority: {message}")
            }
            Self::Conflict(message) => write!(
                formatter,
                "extension provider authority conflict: {message}"
            ),
            Self::NotFound => write!(formatter, "extension provider authority not found"),
        }
    }
}

impl std::error::Error for ExtensionProviderAuthorityError {}

impl From<sqlx::Error> for ExtensionProviderAuthorityError {
    fn from(error: sqlx::Error) -> Self {
        Self::Db(error)
    }
}

#[derive(FromRow)]
struct ProviderPolicyDbRow {
    company_id: Uuid,
    capability: String,
    state_version: i64,
    constraints: SqlxJson<ProviderConstraints>,
    policy_digest: String,
    latest_receipt_id: Uuid,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(FromRow)]
struct ProviderAuthorityDbRow {
    company_id: Uuid,
    extension_row_id: Uuid,
    extension_id: String,
    extension_version: String,
    capability: String,
    state_version: i64,
    effect: String,
    resource_scopes: SqlxJson<Vec<ExtensionResourceScope>>,
    residency: String,
    health_status: String,
    health_observed_at: DateTime<Utc>,
    negotiated_features: SqlxJson<ExtensionFeatureSet>,
    policy_denials: SqlxJson<Vec<String>>,
    tenant_preference_rank: i32,
    quality_millis: i32,
    estimated_cost_microunits: i64,
    latest_receipt_id: Uuid,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

fn validate_identifier(name: &str, value: &str) -> Result<(), ExtensionProviderAuthorityError> {
    let mut chars = value.chars();
    let valid_first = chars.next().is_some_and(|ch| ch.is_ascii_alphanumeric());
    if !valid_first
        || value.len() > 256
        || !chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | ':' | '/' | '-'))
    {
        return Err(ExtensionProviderAuthorityError::Invalid(format!(
            "{name} must be a bounded portable identifier"
        )));
    }
    Ok(())
}

fn validate_actor_reason(actor: &str, reason: &str) -> Result<(), ExtensionProviderAuthorityError> {
    if actor.trim().is_empty() || actor.len() > MAX_ACTOR_BYTES {
        return Err(ExtensionProviderAuthorityError::Invalid(
            "actor must contain 1..=256 bytes".into(),
        ));
    }
    if reason.trim().is_empty() || reason.len() > MAX_REASON_BYTES {
        return Err(ExtensionProviderAuthorityError::Invalid(
            "reason must contain 1..=2048 bytes".into(),
        ));
    }
    Ok(())
}

fn effect_name(effect: EffectClass) -> &'static str {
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

fn parse_effect(value: &str) -> Result<EffectClass, ExtensionProviderAuthorityError> {
    match value {
        "pure" => Ok(EffectClass::Pure),
        "read_only" => Ok(EffectClass::ReadOnly),
        "local_artifact" => Ok(EffectClass::LocalArtifact),
        "database_mutation" => Ok(EffectClass::DatabaseMutation),
        "workspace_mutation" => Ok(EffectClass::WorkspaceMutation),
        "external_mutation" => Ok(EffectClass::ExternalMutation),
        "financial_effect" => Ok(EffectClass::FinancialEffect),
        "communication_effect" => Ok(EffectClass::CommunicationEffect),
        "identity_or_permission_change" => Ok(EffectClass::IdentityOrPermissionChange),
        "destructive_effect" => Ok(EffectClass::DestructiveEffect),
        other => Err(ExtensionProviderAuthorityError::Invalid(format!(
            "stored effect '{other}' is invalid"
        ))),
    }
}

fn parse_health(value: &str) -> Result<ProviderHealthStatus, ExtensionProviderAuthorityError> {
    match value {
        "healthy" => Ok(ProviderHealthStatus::Healthy),
        "degraded" => Ok(ProviderHealthStatus::Degraded),
        "unhealthy" => Ok(ProviderHealthStatus::Unhealthy),
        "unknown" => Ok(ProviderHealthStatus::Unknown),
        other => Err(ExtensionProviderAuthorityError::Invalid(format!(
            "stored health status '{other}' is invalid"
        ))),
    }
}

fn health_name(value: ProviderHealthStatus) -> &'static str {
    value.as_str()
}

fn canonical_digest<T: Serialize>(value: &T) -> Result<String, ExtensionProviderAuthorityError> {
    let bytes = serde_json::to_vec(value).map_err(|error| {
        ExtensionProviderAuthorityError::Invalid(format!(
            "authority snapshot is not serializable: {error}"
        ))
    })?;
    Ok(format!("sha256:{:x}", Sha256::digest(bytes)))
}

fn policy_entry(row: ProviderPolicyDbRow) -> ExtensionProviderPolicyEntry {
    ExtensionProviderPolicyEntry {
        company_id: row.company_id,
        capability: row.capability,
        state_version: row.state_version,
        constraints: row.constraints.0,
        policy_digest: row.policy_digest,
        latest_receipt_id: row.latest_receipt_id,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

fn authority_entry(
    row: &ProviderAuthorityDbRow,
) -> Result<ExtensionProviderAuthorityEntry, ExtensionProviderAuthorityError> {
    Ok(ExtensionProviderAuthorityEntry {
        company_id: row.company_id,
        extension_row_id: row.extension_row_id,
        capability: row.capability.clone(),
        state_version: row.state_version,
        authority: ExtensionProviderAuthorityInput {
            effect: parse_effect(&row.effect)?,
            resource_scopes: row.resource_scopes.0.clone(),
            residency: row.residency.clone(),
            health_status: parse_health(&row.health_status)?,
            health_observed_at: row.health_observed_at,
            negotiated_features: row.negotiated_features.0.clone(),
            policy_denials: row.policy_denials.0.clone(),
            tenant_preference_rank: u32::try_from(row.tenant_preference_rank).map_err(|_| {
                ExtensionProviderAuthorityError::Invalid("stored preference rank is invalid".into())
            })?,
            quality_millis: u16::try_from(row.quality_millis).map_err(|_| {
                ExtensionProviderAuthorityError::Invalid("stored quality is invalid".into())
            })?,
            estimated_cost_microunits: u64::try_from(row.estimated_cost_microunits).map_err(
                |_| ExtensionProviderAuthorityError::Invalid("stored cost is invalid".into()),
            )?,
        },
        latest_receipt_id: row.latest_receipt_id,
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}

async fn insert_receipt(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    action: &str,
    subject_type: &str,
    subject_id: &str,
    payload: Value,
) -> Result<Uuid, ExtensionProviderAuthorityError> {
    Ok(sqlx::query_scalar(
        r#"INSERT INTO governance_events
               (company_id,actor,origin,action,subject_type,subject_id,payload)
           VALUES ($1,$2,'system',$3,$4,$5,$6) RETURNING id"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(action)
    .bind(subject_type)
    .bind(subject_id)
    .bind(payload)
    .fetch_one(&mut **tx)
    .await?)
}

pub async fn record_provider_policy(
    pool: &PgPool,
    company_id: Uuid,
    capability: &str,
    constraints: ProviderConstraints,
    expected_state_version: Option<i64>,
    actor: &str,
    reason: &str,
) -> Result<ExtensionProviderPolicyEntry, ExtensionProviderAuthorityError> {
    validate_identifier("capability", capability)?;
    validate_actor_reason(actor, reason)?;
    constraints
        .validate()
        .map_err(|error| ExtensionProviderAuthorityError::Invalid(error.to_string()))?;
    let policy_digest = canonical_digest(&constraints)?;
    let mut tx = pool.begin().await?;
    let current = sqlx::query_as::<_, ProviderPolicyDbRow>(
        r#"SELECT company_id,capability,state_version,constraints,policy_digest,
                  latest_receipt_id,created_at,updated_at
             FROM company_extension_provider_policies
            WHERE company_id=$1 AND capability=$2 FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(capability)
    .fetch_optional(&mut *tx)
    .await?;
    let next_version = match (current.as_ref(), expected_state_version) {
        (None, None | Some(0)) => 1,
        (None, Some(_)) => {
            return Err(ExtensionProviderAuthorityError::Conflict(
                "provider policy does not yet exist".into(),
            ));
        }
        (Some(row), Some(expected)) if expected == row.state_version => row.state_version + 1,
        (Some(_), _) => {
            return Err(ExtensionProviderAuthorityError::Conflict(
                "provider policy CAS is stale or missing".into(),
            ));
        }
    };
    let receipt_id = insert_receipt(
        &mut tx, company_id, actor, "extension_provider_policy_recorded",
        "extension_provider_policy", capability,
        json!({"schema":"hsm.company_os.extension_provider_policy_receipt.v1","capability":capability,"stateVersion":next_version,"policyDigest":policy_digest,"constraints":constraints,"reason":reason}),
    ).await?;
    let row = if next_version == 1 {
        sqlx::query_as::<_, ProviderPolicyDbRow>(
            r#"INSERT INTO company_extension_provider_policies
               (company_id,capability,state_version,constraints,policy_digest,latest_receipt_id)
           VALUES ($1,$2,$3,$4,$5,$6)
           RETURNING company_id,capability,state_version,constraints,policy_digest,
                     latest_receipt_id,created_at,updated_at"#,
        )
        .bind(company_id)
        .bind(capability)
        .bind(next_version)
        .bind(SqlxJson(&constraints))
        .bind(&policy_digest)
        .bind(receipt_id)
        .fetch_one(&mut *tx)
        .await?
    } else {
        sqlx::query_as::<_, ProviderPolicyDbRow>(
            r#"UPDATE company_extension_provider_policies SET
                   state_version=$3,constraints=$4,policy_digest=$5,latest_receipt_id=$6
                WHERE company_id=$1 AND capability=$2 AND state_version=$7
            RETURNING company_id,capability,state_version,constraints,policy_digest,
                      latest_receipt_id,created_at,updated_at"#,
        )
        .bind(company_id)
        .bind(capability)
        .bind(next_version)
        .bind(SqlxJson(&constraints))
        .bind(&policy_digest)
        .bind(receipt_id)
        .bind(next_version - 1)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| {
            ExtensionProviderAuthorityError::Conflict("provider policy CAS lost".into())
        })?
    };
    sqlx::query(
        r#"INSERT INTO company_extension_provider_policy_events
               (company_id,capability,sequence,constraints,policy_digest,receipt_id,actor,reason)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8)"#,
    )
    .bind(company_id)
    .bind(capability)
    .bind(next_version)
    .bind(SqlxJson(&constraints))
    .bind(&policy_digest)
    .bind(receipt_id)
    .bind(actor)
    .bind(reason)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(policy_entry(row))
}

pub async fn record_provider_authority(
    pool: &PgPool,
    company_id: Uuid,
    extension_row_id: Uuid,
    capability: &str,
    mut authority: ExtensionProviderAuthorityInput,
    expected_state_version: Option<i64>,
    actor: &str,
    reason: &str,
) -> Result<ExtensionProviderAuthorityEntry, ExtensionProviderAuthorityError> {
    validate_identifier("capability", capability)?;
    validate_identifier("residency", &authority.residency)?;
    validate_actor_reason(actor, reason)?;
    if authority.resource_scopes.is_empty() {
        return Err(ExtensionProviderAuthorityError::Invalid(
            "resource scopes must not be empty".into(),
        ));
    }
    for resource in &authority.resource_scopes {
        resource
            .validate()
            .map_err(|error| ExtensionProviderAuthorityError::Invalid(error.to_string()))?;
    }
    if authority.quality_millis > 1000
        || authority.estimated_cost_microunits > 9_007_199_254_740_991
    {
        return Err(ExtensionProviderAuthorityError::Invalid(
            "quality or cost is outside the portable fixed-point range".into(),
        ));
    }
    let mut tx = pool.begin().await?;
    let identity: Option<(String, String, SqlxJson<Value>, SqlxJson<Value>)> = sqlx::query_as(
        "SELECT extension_id,version,manifest,granted_capabilities FROM company_extensions WHERE company_id=$1 AND id=$2 FOR SHARE",
    ).bind(company_id).bind(extension_row_id).fetch_optional(&mut *tx).await?;
    let Some((extension_id, extension_version, manifest, granted_capabilities)) = identity else {
        return Err(ExtensionProviderAuthorityError::NotFound);
    };
    let manifest: ExtensionManifest = serde_json::from_value(manifest.0).map_err(|error| {
        ExtensionProviderAuthorityError::Invalid(format!(
            "canonical extension manifest cannot be decoded: {error}"
        ))
    })?;
    let manifest_capability = manifest
        .spec
        .capabilities
        .iter()
        .find(|declared| declared.id == capability)
        .ok_or_else(|| {
            ExtensionProviderAuthorityError::Invalid(
                "provider authority capability is absent from the canonical manifest".into(),
            )
        })?;
    if manifest_capability.effect != authority.effect {
        return Err(ExtensionProviderAuthorityError::Invalid(
            "provider authority effect does not match the canonical manifest".into(),
        ));
    }
    let granted = granted_capabilities.0.as_array().is_some_and(|values| {
        values
            .iter()
            .any(|value| value.as_str() == Some(capability))
    });
    if !granted {
        return Err(ExtensionProviderAuthorityError::Invalid(
            "provider authority capability is not currently granted by the host".into(),
        ));
    }
    let current_version: Option<i64> = sqlx::query_scalar(
        "SELECT state_version FROM company_extension_provider_authority WHERE company_id=$1 AND extension_row_id=$2 AND capability=$3 FOR UPDATE",
    ).bind(company_id).bind(extension_row_id).bind(capability).fetch_optional(&mut *tx).await?;
    let next_version = match (current_version, expected_state_version) {
        (None, None | Some(0)) => 1,
        (None, Some(_)) => {
            return Err(ExtensionProviderAuthorityError::Conflict(
                "provider authority does not yet exist".into(),
            ));
        }
        (Some(current), Some(expected)) if expected == current => current + 1,
        (Some(_), _) => {
            return Err(ExtensionProviderAuthorityError::Conflict(
                "provider authority CAS is stale or missing".into(),
            ));
        }
    };
    // The JSON event is parsed by PostgreSQL (rounding), while SQLx binds
    // a binary timestamp (truncating). Use one value for both and the receipt.
    authority.health_observed_at =
        chrono::SubsecRound::trunc_subsecs(authority.health_observed_at, 6);
    let subject_id = format!("{extension_row_id}:{capability}");
    let receipt_id = insert_receipt(
        &mut tx, company_id, actor, "extension_provider_authority_recorded",
        "extension_provider_authority", &subject_id,
        json!({"schema":"hsm.company_os.extension_provider_authority_receipt.v1","extensionRowId":extension_row_id,"extensionId":extension_id,"extensionVersion":extension_version,"capability":capability,"stateVersion":next_version,"authority":authority,"reason":reason}),
    ).await?;
    let insert_sql = r#"INSERT INTO company_extension_provider_authority
               (company_id,extension_row_id,capability,state_version,effect,resource_scopes,
                residency,health_status,health_observed_at,negotiated_features,policy_denials,
                tenant_preference_rank,quality_millis,estimated_cost_microunits,latest_receipt_id)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15)
           RETURNING company_id,extension_row_id,$16::text extension_id,$17::text extension_version,
                     capability,state_version,effect,resource_scopes,residency,health_status,
                     health_observed_at,negotiated_features,policy_denials,tenant_preference_rank,
                     quality_millis,estimated_cost_microunits,latest_receipt_id,created_at,updated_at"#;
    let update_sql = r#"UPDATE company_extension_provider_authority SET
               state_version=$4,effect=$5,resource_scopes=$6,residency=$7,
               health_status=$8,health_observed_at=$9,negotiated_features=$10,
               policy_denials=$11,tenant_preference_rank=$12,quality_millis=$13,
               estimated_cost_microunits=$14,latest_receipt_id=$15
           WHERE company_id=$1 AND extension_row_id=$2 AND capability=$3 AND state_version=$16
           RETURNING company_id,extension_row_id,$17::text extension_id,$18::text extension_version,
                     capability,state_version,effect,resource_scopes,residency,health_status,
                     health_observed_at,negotiated_features,policy_denials,tenant_preference_rank,
                     quality_millis,estimated_cost_microunits,latest_receipt_id,created_at,updated_at"#;
    let mut query = sqlx::query_as::<_, ProviderAuthorityDbRow>(if next_version == 1 {
        insert_sql
    } else {
        update_sql
    })
    .bind(company_id)
    .bind(extension_row_id)
    .bind(capability)
    .bind(next_version)
    .bind(effect_name(authority.effect))
    .bind(SqlxJson(&authority.resource_scopes))
    .bind(&authority.residency)
    .bind(health_name(authority.health_status))
    .bind(authority.health_observed_at)
    .bind(SqlxJson(&authority.negotiated_features))
    .bind(SqlxJson(&authority.policy_denials))
    .bind(
        i32::try_from(authority.tenant_preference_rank).map_err(|_| {
            ExtensionProviderAuthorityError::Invalid(
                "preference rank exceeds PostgreSQL integer".into(),
            )
        })?,
    )
    .bind(i32::from(authority.quality_millis))
    .bind(i64::try_from(authority.estimated_cost_microunits).expect("portable cost fits i64"))
    .bind(receipt_id);
    if next_version == 1 {
        query = query.bind(&extension_id).bind(&extension_version);
    } else {
        query = query
            .bind(next_version - 1)
            .bind(&extension_id)
            .bind(&extension_version);
    }
    let row = query.fetch_optional(&mut *tx).await?.ok_or_else(|| {
        ExtensionProviderAuthorityError::Conflict("provider authority CAS lost".into())
    })?;
    let snapshot = serde_json::to_value(authority)
        .map_err(|error| ExtensionProviderAuthorityError::Invalid(error.to_string()))?;
    sqlx::query(
        r#"INSERT INTO company_extension_provider_authority_events
               (company_id,extension_row_id,capability,sequence,snapshot,receipt_id,actor,reason)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8)"#,
    )
    .bind(company_id)
    .bind(extension_row_id)
    .bind(capability)
    .bind(next_version)
    .bind(snapshot)
    .bind(receipt_id)
    .bind(actor)
    .bind(reason)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    authority_entry(&row)
}

pub async fn load_provider_policy(
    pool: &PgPool,
    company_id: Uuid,
    capability: &str,
) -> Result<ExtensionProviderPolicyEntry, ExtensionProviderAuthorityError> {
    let row = sqlx::query_as::<_, ProviderPolicyDbRow>(
        r#"SELECT company_id,capability,state_version,constraints,policy_digest,
                  latest_receipt_id,created_at,updated_at
             FROM company_extension_provider_policies
            WHERE company_id=$1 AND capability=$2"#,
    )
    .bind(company_id)
    .bind(capability)
    .fetch_optional(pool)
    .await?
    .ok_or(ExtensionProviderAuthorityError::NotFound)?;
    let entry = policy_entry(row);
    if canonical_digest(&entry.constraints)? != entry.policy_digest {
        return Err(ExtensionProviderAuthorityError::Invalid(
            "provider policy digest does not match its canonical constraints".into(),
        ));
    }
    Ok(entry)
}

pub(crate) async fn project_provider_candidates(
    pool: &PgPool,
    company_id: Uuid,
    capability: &str,
) -> Result<Vec<(Uuid, ExtensionProviderCandidate)>, ExtensionProviderAuthorityError> {
    let rows = sqlx::query_as::<_, ProviderAuthorityDbRow>(
        r#"SELECT authority.company_id,authority.extension_row_id,
                  extension.extension_id,extension.version extension_version,
                  authority.capability,authority.state_version,authority.effect,
                  authority.resource_scopes,authority.residency,authority.health_status,
                  authority.health_observed_at,authority.negotiated_features,
                  authority.policy_denials,authority.tenant_preference_rank,
                  authority.quality_millis,authority.estimated_cost_microunits,
                  authority.latest_receipt_id,authority.created_at,authority.updated_at
             FROM company_extension_provider_authority authority
             JOIN company_extensions extension
               ON extension.company_id=authority.company_id
              AND extension.id=authority.extension_row_id
            WHERE authority.company_id=$1 AND authority.capability=$2
            ORDER BY extension.extension_id,extension.version,authority.extension_row_id"#,
    )
    .bind(company_id)
    .bind(capability)
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(|row| {
            let entry = authority_entry(&row)?;
            Ok((
                row.extension_row_id,
                ExtensionProviderCandidate {
                    extension_id: row.extension_id,
                    extension_version: row.extension_version,
                    admission_status: ProviderAdmissionStatus::Staged,
                    tenant_enabled: false,
                    policy_denials: entry.authority.policy_denials,
                    capability: entry.capability,
                    effect: entry.authority.effect,
                    resources: entry.authority.resource_scopes,
                    residency: entry.authority.residency,
                    health_status: entry.authority.health_status,
                    health_observed_at: entry.authority.health_observed_at,
                    features: entry.authority.negotiated_features,
                    tenant_preference_rank: entry.authority.tenant_preference_rank,
                    quality_millis: entry.authority.quality_millis,
                    estimated_cost_microunits: entry.authority.estimated_cost_microunits,
                },
            ))
        })
        .collect()
}
