//! Extension manifest and trust lifecycle (Task 16).
//!
//! `staged → reviewed → trusted` plus `quarantined | disabled | revoked`.
//! Installation grants nothing; a trusted status requires an explicit operator
//! acknowledgement. Manifest identity is content-addressed by hashing the
//! canonical manifest bytes with signature/checksum fields excluded. Every
//! status change bumps a generation epoch that invokers must present, and kill
//! switches at global/company/extension/version/run scope veto invocation.

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use chrono::{DateTime, Duration, SubsecRound, Utc};
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use hsm_api_contract::extension::{
    CapabilityGrant, CapabilityToken, ExtensionContractError, ExtensionManifest,
    EXTENSION_TOKEN_SCHEMA, MAX_EXTENSION_TOKEN_LIFETIME,
};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

#[derive(Debug)]
pub enum ExtensionTrustError {
    Db(sqlx::Error),
    /// Unsigned artifact in production mode, tampering, or schema drift.
    ManifestRejected(String),
    /// Illegal lifecycle transition.
    InvalidTransition {
        from: String,
        to: String,
    },
    /// The caller based a mutation on an obsolete registry projection.
    StaleGeneration {
        expected: i64,
        actual: i64,
    },
    /// Invocation refused: not trusted, stale epoch, or an active kill switch.
    InvocationRefused(String),
}

impl std::fmt::Display for ExtensionTrustError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Db(e) => write!(f, "extension trust db: {e}"),
            Self::ManifestRejected(reason) => write!(f, "manifest rejected: {reason}"),
            Self::InvalidTransition { from, to } => {
                write!(f, "invalid trust transition {from} -> {to}")
            }
            Self::StaleGeneration { expected, actual } => {
                write!(
                    f,
                    "stale extension generation: expected {expected}, actual {actual}"
                )
            }
            Self::InvocationRefused(reason) => write!(f, "invocation refused: {reason}"),
        }
    }
}
impl std::error::Error for ExtensionTrustError {}
impl From<sqlx::Error> for ExtensionTrustError {
    fn from(e: sqlx::Error) -> Self {
        Self::Db(e)
    }
}

/// Hash the canonical manifest bytes with signature/checksum fields excluded,
/// object keys recursively sorted (insertion order never changes identity).
pub(crate) fn canonical_manifest_bytes(manifest: &Value) -> Vec<u8> {
    fn canonicalize(value: &Value, top_level: bool) -> Value {
        match value {
            Value::Object(map) => {
                let mut entries: Vec<(&String, &Value)> = map
                    .iter()
                    .filter(|(k, _)| {
                        !(top_level && matches!(k.as_str(), "signature" | "checksum" | "signer"))
                    })
                    .collect();
                entries.sort_by(|a, b| a.0.cmp(b.0));
                let mut sorted = serde_json::Map::new();
                for (k, v) in entries {
                    sorted.insert(k.clone(), canonicalize(v, false));
                }
                Value::Object(sorted)
            }
            Value::Array(items) => {
                Value::Array(items.iter().map(|v| canonicalize(v, false)).collect())
            }
            other => other.clone(),
        }
    }
    serde_json::to_vec(&canonicalize(manifest, true)).expect("canonical manifest serializes")
}

pub fn canonical_manifest_hash(manifest: &Value) -> String {
    format!(
        "sha256:{:x}",
        Sha256::digest(canonical_manifest_bytes(manifest))
    )
}

/// A signer admitted by company policy. The detached Ed25519 signature in the
/// manifest is verified against this exact key; a matching signer label alone
/// never establishes authenticity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustedSigner<'a> {
    pub signer: &'a str,
    pub public_key_base64: &'a str,
}

fn verify_manifest_signature(
    manifest: &Value,
    trusted_signers: &[TrustedSigner<'_>],
) -> Result<(), ExtensionTrustError> {
    let signer = manifest
        .get("signer")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            ExtensionTrustError::ManifestRejected("unsigned production artifact refused".into())
        })?;
    let signature = manifest
        .get("signature")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            ExtensionTrustError::ManifestRejected("unsigned production artifact refused".into())
        })?;
    let trusted = trusted_signers
        .iter()
        .find(|candidate| candidate.signer == signer)
        .ok_or_else(|| {
            ExtensionTrustError::ManifestRejected(format!("unknown signer `{signer}`"))
        })?;
    let public_key: [u8; 32] = BASE64
        .decode(trusted.public_key_base64)
        .map_err(|_| {
            ExtensionTrustError::ManifestRejected(format!(
                "trusted signer `{signer}` has an invalid public key"
            ))
        })?
        .try_into()
        .map_err(|_| {
            ExtensionTrustError::ManifestRejected(format!(
                "trusted signer `{signer}` has an invalid public key"
            ))
        })?;
    let verifying_key = VerifyingKey::from_bytes(&public_key).map_err(|_| {
        ExtensionTrustError::ManifestRejected(format!(
            "trusted signer `{signer}` has an invalid public key"
        ))
    })?;
    let signature = Signature::from_slice(&BASE64.decode(signature).map_err(|_| {
        ExtensionTrustError::ManifestRejected("manifest signature is not valid base64".into())
    })?)
    .map_err(|_| {
        ExtensionTrustError::ManifestRejected("manifest signature has an invalid length".into())
    })?;
    verifying_key
        .verify(&canonical_manifest_bytes(manifest), &signature)
        .map_err(|_| {
            ExtensionTrustError::ManifestRejected(
                "manifest detached signature verification failed".into(),
            )
        })
}

/// Why a signed manifest was not bound to the package being admitted. The
/// codes are catalogued in `docs/company-os/REASON_CODE_CATALOG.v1.json`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PackageBindingRefusal {
    pub reason_code: &'static str,
    pub detail: &'static str,
}

impl PackageBindingRefusal {
    pub(crate) const DIGEST_MISSING: Self = Self {
        reason_code: "extension_package_digest_missing",
        detail: "signed extension manifest must declare metadata.digest for its package",
    };
    pub(crate) const DIGEST_MISMATCH: Self = Self {
        reason_code: "extension_package_digest_mismatch",
        detail: "artifact digest does not match the signed manifest metadata.digest",
    };
}

/// Bind a signed manifest to the package bytes being admitted. The detached
/// signature covers `metadata.digest`, so requiring it to equal the admitted
/// package digest makes the signature attest to the code that will run, not
/// only to the manifest's claims. A manifest without a digest fails closed.
pub(crate) fn verify_signed_package_binding(
    manifest: &Value,
    package_digest: &str,
) -> Result<(), PackageBindingRefusal> {
    fn sha256_hex(digest: &str) -> Option<&str> {
        digest
            .strip_prefix("sha256:")
            .filter(|hex| hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
    }
    let declared = manifest
        .pointer("/metadata/digest")
        .and_then(Value::as_str)
        .filter(|digest| !digest.trim().is_empty())
        .ok_or(PackageBindingRefusal::DIGEST_MISSING)?;
    match (sha256_hex(declared), sha256_hex(package_digest)) {
        (Some(declared), Some(package)) if declared.eq_ignore_ascii_case(package) => Ok(()),
        _ => Err(PackageBindingRefusal::DIGEST_MISMATCH),
    }
}

/// Registered extension row projection.
#[derive(Clone, Debug, sqlx::FromRow)]
pub struct ExtensionRow {
    pub id: Uuid,
    pub extension_id: String,
    pub version: String,
    pub manifest_hash: String,
    pub status: String,
    pub generation_epoch: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CapabilityTokenContext {
    pub company_id: Uuid,
    pub principal_id: Uuid,
    pub task_id: Option<Uuid>,
    pub run_id: Option<Uuid>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProviderResolutionAuthority {
    pub resolution_receipt_id: Uuid,
    pub rollout_id: Uuid,
    pub rollout_state_version: i64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionRegistryEntry {
    pub id: Uuid,
    pub company_id: Uuid,
    pub extension_id: String,
    pub version: String,
    pub publisher: String,
    pub manifest_hash: String,
    pub status: String,
    pub generation_epoch: i64,
    pub requested_capabilities: Value,
    pub granted_capabilities: Value,
    pub manifest: Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct ExtensionRegistryDbRow {
    id: Uuid,
    company_id: Uuid,
    extension_id: String,
    version: String,
    publisher: String,
    manifest_hash: String,
    status: String,
    generation_epoch: i64,
    requested_capabilities: SqlxJson<Value>,
    granted_capabilities: SqlxJson<Value>,
    manifest: SqlxJson<Value>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct ExtensionAuthorityDbRow {
    extension_id: String,
    version: String,
    manifest_hash: String,
    status: String,
    generation_epoch: i64,
    granted_capabilities: SqlxJson<Value>,
    manifest: SqlxJson<Value>,
}

#[derive(Debug, sqlx::FromRow)]
struct CapabilityTokenDbRow {
    token_id: Uuid,
    company_id: Uuid,
    extension_row_id: Uuid,
    principal_id: Uuid,
    task_id: Option<Uuid>,
    run_id: Option<Uuid>,
    extension_id: String,
    extension_version: String,
    grants: SqlxJson<Value>,
    audience: String,
    issued_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    generation_epoch: i64,
    delegable: bool,
    revoked: bool,
    rollout_id: Option<Uuid>,
    rollout_state_version: Option<i64>,
    provider_resolution_receipt_id: Option<Uuid>,
}

const REQUIRED_MANIFEST_FIELDS: [&str; 4] =
    ["extension_id", "version", "publisher", "capabilities"];

fn string_array(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
}

fn registry_entry(row: ExtensionRegistryDbRow) -> ExtensionRegistryEntry {
    ExtensionRegistryEntry {
        id: row.id,
        company_id: row.company_id,
        extension_id: row.extension_id,
        version: row.version,
        publisher: row.publisher,
        manifest_hash: row.manifest_hash,
        status: row.status,
        generation_epoch: row.generation_epoch,
        requested_capabilities: row.requested_capabilities.0,
        granted_capabilities: row.granted_capabilities.0,
        manifest: row.manifest.0,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

pub(crate) async fn get_registry_entry_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    row_id: Uuid,
) -> Result<ExtensionRegistryEntry, sqlx::Error> {
    let row = sqlx::query_as::<_, ExtensionRegistryDbRow>(
        r#"SELECT id, company_id, extension_id, version, publisher, manifest_hash,
                  status, generation_epoch, requested_capabilities,
                  granted_capabilities, manifest, created_at, updated_at
             FROM company_extensions
            WHERE id = $1 AND company_id = $2"#,
    )
    .bind(row_id)
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(registry_entry(row))
}

fn parse_universal_manifest(value: &Value) -> Result<ExtensionManifest, ExtensionTrustError> {
    let parsed: ExtensionManifest = serde_json::from_value(value.clone()).map_err(|error| {
        ExtensionTrustError::ManifestRejected(format!(
            "universal manifest cannot be decoded: {error}"
        ))
    })?;
    parsed.validate().map_err(|error| {
        ExtensionTrustError::ManifestRejected(format!(
            "universal manifest contract rejected: {error}"
        ))
    })?;
    Ok(parsed)
}

/// Register (stage) an extension. Never grants authority. In production mode
/// (`require_signature=true`) unsigned artifacts are rejected. The provided
/// expected hash must match the canonical manifest hash (tamper check).
pub(crate) async fn register_extension_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    manifest: &Value,
    expected_hash: &str,
    require_signature: bool,
    trusted_signers: &[TrustedSigner<'_>],
) -> Result<ExtensionRow, ExtensionTrustError> {
    let universal_manifest = if manifest.get("apiVersion").is_some() {
        Some(parse_universal_manifest(manifest)?)
    } else {
        for field in REQUIRED_MANIFEST_FIELDS {
            if manifest.get(field).is_none() {
                return Err(ExtensionTrustError::ManifestRejected(format!(
                    "manifest missing required field {field} (schema drift)"
                )));
            }
        }
        for field in ["extension_id", "version", "publisher"] {
            if !manifest[field].is_string() {
                return Err(ExtensionTrustError::ManifestRejected(format!(
                    "manifest field `{field}` must be a string (schema drift)"
                )));
            }
        }
        None
    };
    let actual = canonical_manifest_hash(manifest);
    if actual != expected_hash {
        return Err(ExtensionTrustError::ManifestRejected(format!(
            "manifest hash mismatch: expected {expected_hash}, computed {actual}"
        )));
    }
    let signer = manifest.get("signer").and_then(Value::as_str);
    let signature = manifest.get("signature").and_then(Value::as_str);
    if require_signature {
        verify_manifest_signature(manifest, trusted_signers)?;
    }
    let (extension_id, version, publisher, requested_capabilities) =
        if let Some(ref universal) = universal_manifest {
            (
                universal.metadata.id.clone(),
                universal.metadata.version.clone(),
                universal.metadata.publisher.clone(),
                universal
                    .spec
                    .capabilities
                    .iter()
                    .map(|capability| capability.id.clone())
                    .collect::<Vec<_>>(),
            )
        } else {
            (
                manifest["extension_id"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                manifest["version"].as_str().unwrap_or_default().to_owned(),
                manifest["publisher"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                string_array(&manifest["capabilities"]),
            )
        };
    let row = sqlx::query_as::<_, ExtensionRow>(
        r#"INSERT INTO company_extensions
           (company_id, extension_id, version, manifest_hash, publisher, signer, signature,
            provenance, requested_capabilities, manifest, status)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, 'staged')
           RETURNING id, extension_id, version, manifest_hash, status, generation_epoch"#,
    )
    .bind(company_id)
    .bind(&extension_id)
    .bind(&version)
    .bind(&actual)
    .bind(&publisher)
    .bind(signer)
    .bind(signature)
    .bind(SqlxJson(
        manifest.get("provenance").cloned().unwrap_or(json!({})),
    ))
    .bind(SqlxJson(json!(requested_capabilities)))
    .bind(SqlxJson(manifest.clone()))
    .fetch_one(&mut **tx)
    .await?;
    Ok(row)
}

pub async fn register_extension(
    pool: &PgPool,
    company_id: Uuid,
    manifest: &Value,
    expected_hash: &str,
    require_signature: bool,
    trusted_signers: &[TrustedSigner<'_>],
) -> Result<ExtensionRow, ExtensionTrustError> {
    let universal_manifest = if manifest.get("apiVersion").is_some() {
        Some(parse_universal_manifest(manifest)?)
    } else {
        // Compatibility projection for the pre-universal adapter manifest.
        // New registrations should use the universal shape; old callers are
        // retained so installation does not silently break during migration.
        for field in REQUIRED_MANIFEST_FIELDS {
            if manifest.get(field).is_none() {
                return Err(ExtensionTrustError::ManifestRejected(format!(
                    "manifest missing required field `{field}` (schema drift)"
                )));
            }
        }
        for field in ["extension_id", "version", "publisher"] {
            if !manifest[field].is_string() {
                return Err(ExtensionTrustError::ManifestRejected(format!(
                    "manifest field `{field}` must be a string (schema drift)"
                )));
            }
        }
        None
    };
    // Tamper check: canonical bytes must hash to the expected identity.
    let actual = canonical_manifest_hash(manifest);
    if actual != expected_hash {
        return Err(ExtensionTrustError::ManifestRejected(format!(
            "manifest hash mismatch: expected {expected_hash}, computed {actual}"
        )));
    }
    // Signature policy.
    let signer = manifest.get("signer").and_then(Value::as_str);
    let signature = manifest.get("signature").and_then(Value::as_str);
    if require_signature {
        verify_manifest_signature(manifest, trusted_signers)?;
    }

    let (extension_id, version, publisher, requested_capabilities) =
        if let Some(ref universal) = universal_manifest {
            (
                universal.metadata.id.clone(),
                universal.metadata.version.clone(),
                universal.metadata.publisher.clone(),
                universal
                    .spec
                    .capabilities
                    .iter()
                    .map(|capability| capability.id.clone())
                    .collect::<Vec<_>>(),
            )
        } else {
            (
                manifest["extension_id"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                manifest["version"].as_str().unwrap_or_default().to_string(),
                manifest["publisher"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                string_array(&manifest["capabilities"]),
            )
        };

    let row = sqlx::query_as::<_, ExtensionRow>(
        r#"INSERT INTO company_extensions
           (company_id, extension_id, version, manifest_hash, publisher, signer, signature,
            provenance, requested_capabilities, manifest, status)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, 'staged')
           RETURNING id, extension_id, version, manifest_hash, status, generation_epoch"#,
    )
    .bind(company_id)
    .bind(&extension_id)
    .bind(&version)
    .bind(&actual)
    .bind(&publisher)
    .bind(signer)
    .bind(signature)
    .bind(SqlxJson(
        manifest.get("provenance").cloned().unwrap_or(json!({})),
    ))
    .bind(SqlxJson(json!(requested_capabilities)))
    .bind(SqlxJson(manifest.clone()))
    .fetch_one(pool)
    .await?;
    Ok(row)
}

/// Read the tenant-scoped extension registry projection. This intentionally
/// queries `company_extensions`, the same table used by trust transitions and
/// host dispatch; there is no parallel installation registry.
pub async fn list_registry(
    pool: &PgPool,
    company_id: Uuid,
    status: Option<&str>,
    extension_id: Option<&str>,
    limit: i64,
) -> Result<Vec<ExtensionRegistryEntry>, sqlx::Error> {
    let limit = limit.clamp(1, 500);
    let rows = sqlx::query_as::<_, ExtensionRegistryDbRow>(
        r#"SELECT id, company_id, extension_id, version, publisher, manifest_hash,
                  status, generation_epoch, requested_capabilities,
                  granted_capabilities, manifest, created_at, updated_at
             FROM company_extensions
            WHERE company_id = $1
              AND ($2::text IS NULL OR status = $2)
              AND ($3::text IS NULL OR extension_id = $3)
            ORDER BY extension_id, version DESC
            LIMIT $4"#,
    )
    .bind(company_id)
    .bind(status)
    .bind(extension_id)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(registry_entry).collect())
}

/// Read one installed version from the canonical registry projection.
pub async fn get_registry_entry(
    pool: &PgPool,
    company_id: Uuid,
    extension_id: &str,
    version: Option<&str>,
) -> Result<Option<ExtensionRegistryEntry>, sqlx::Error> {
    let row = sqlx::query_as::<_, ExtensionRegistryDbRow>(
        r#"SELECT id, company_id, extension_id, version, publisher, manifest_hash,
                  status, generation_epoch, requested_capabilities,
                  granted_capabilities, manifest, created_at, updated_at
             FROM company_extensions
            WHERE company_id = $1
              AND extension_id = $2
              AND ($3::text IS NULL OR version = $3)
            ORDER BY version DESC
            LIMIT 1"#,
    )
    .bind(company_id)
    .bind(extension_id)
    .bind(version)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(registry_entry))
}

fn transition_allowed(from: &str, to: &str) -> bool {
    matches!(
        (from, to),
        ("staged", "reviewed")
            | ("reviewed", "trusted")
            | ("staged", "quarantined")
            | ("reviewed", "quarantined")
            | ("trusted", "quarantined")
            | ("trusted", "disabled")
            | ("quarantined", "disabled")
            | ("staged", "revoked")
            | ("reviewed", "revoked")
            | ("trusted", "revoked")
            | ("quarantined", "revoked")
            | ("disabled", "revoked")
    )
}

/// Transition the lifecycle. `trusted` requires an operator acknowledgement.
/// Every transition bumps the generation epoch, invalidating live invokers.
pub async fn transition_extension(
    pool: &PgPool,
    company_id: Uuid,
    row_id: Uuid,
    to: &str,
    operator_ack: Option<&str>,
) -> Result<ExtensionRow, ExtensionTrustError> {
    let mut tx = pool.begin().await?;
    let row = transition_extension_tx(&mut tx, company_id, row_id, to, operator_ack, None).await?;
    tx.commit().await?;
    Ok(row)
}

/// Transaction-scoped lifecycle transition used by governed HTTP commands.
/// The row lock and optional epoch fence make validation and mutation atomic.
pub(crate) async fn transition_extension_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    row_id: Uuid,
    to: &str,
    operator_ack: Option<&str>,
    expected_generation_epoch: Option<i64>,
) -> Result<ExtensionRow, ExtensionTrustError> {
    let current: ExtensionRow = sqlx::query_as(
        "SELECT id, extension_id, version, manifest_hash, status, generation_epoch
         FROM company_extensions WHERE id = $1 AND company_id = $2 FOR UPDATE",
    )
    .bind(row_id)
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await?;
    if let Some(expected) = expected_generation_epoch {
        if current.generation_epoch != expected {
            return Err(ExtensionTrustError::StaleGeneration {
                expected,
                actual: current.generation_epoch,
            });
        }
    }
    if !transition_allowed(&current.status, to) {
        return Err(ExtensionTrustError::InvalidTransition {
            from: current.status,
            to: to.to_string(),
        });
    }
    if to == "trusted"
        && operator_ack
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_none()
    {
        return Err(ExtensionTrustError::InvalidTransition {
            from: current.status,
            to: "trusted (operator acknowledgement required)".to_string(),
        });
    }
    let row = sqlx::query_as::<_, ExtensionRow>(
        r#"UPDATE company_extensions
           SET status = $3,
               acknowledged_by = COALESCE($4, acknowledged_by),
               acknowledged_at = CASE WHEN $4 IS NOT NULL THEN now() ELSE acknowledged_at END,
               generation_epoch = generation_epoch + 1,
               updated_at = now()
           WHERE id = $1 AND company_id = $2
           RETURNING id, extension_id, version, manifest_hash, status, generation_epoch"#,
    )
    .bind(row_id)
    .bind(company_id)
    .bind(to)
    .bind(operator_ack)
    .fetch_one(&mut **tx)
    .await?;
    Ok(row)
}

/// Grant capabilities: must be a subset of the requested set.
pub async fn grant_capabilities(
    pool: &PgPool,
    company_id: Uuid,
    row_id: Uuid,
    grants: &[&str],
) -> Result<(), ExtensionTrustError> {
    let requested: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT requested_capabilities FROM company_extensions WHERE id = $1 AND company_id = $2",
    )
    .bind(row_id)
    .bind(company_id)
    .fetch_one(pool)
    .await?;
    let requested: Vec<&str> = requested
        .0
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    for grant in grants {
        if !requested.contains(grant) {
            return Err(ExtensionTrustError::ManifestRejected(format!(
                "grant `{grant}` exceeds requested capabilities"
            )));
        }
    }
    sqlx::query(
        "UPDATE company_extensions SET granted_capabilities = $3, updated_at = now()
         WHERE id = $1 AND company_id = $2",
    )
    .bind(row_id)
    .bind(company_id)
    .bind(SqlxJson(json!(grants)))
    .execute(pool)
    .await?;
    Ok(())
}

/// Authorize one invocation: trusted status, matching epoch, and no active
/// kill switch at any scope. Installation alone never authorizes.
pub async fn authorize_invocation(
    pool: &PgPool,
    company_id: Uuid,
    row_id: Uuid,
    presented_epoch: i64,
    run_id: Option<Uuid>,
) -> Result<(), ExtensionTrustError> {
    let row: ExtensionRow = sqlx::query_as(
        "SELECT id, extension_id, version, manifest_hash, status, generation_epoch
         FROM company_extensions WHERE id = $1 AND company_id = $2",
    )
    .bind(row_id)
    .bind(company_id)
    .fetch_one(pool)
    .await?;
    if row.status != "trusted" {
        return Err(ExtensionTrustError::InvocationRefused(format!(
            "extension is `{}`, not trusted",
            row.status
        )));
    }
    if row.generation_epoch != presented_epoch {
        return Err(ExtensionTrustError::InvocationRefused(format!(
            "stale generation epoch {presented_epoch} (current {})",
            row.generation_epoch
        )));
    }
    let switched: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM company_extension_kill_switches
           WHERE active = TRUE AND (
                 scope = 'global'
              OR (scope = 'company' AND company_id = $1)
              OR (scope = 'extension' AND company_id = $1 AND extension_id = $2)
              OR (scope = 'version' AND company_id = $1 AND extension_id = $2 AND version = $3)
              OR (scope = 'run' AND company_id = $1 AND run_id = $4)
           )"#,
    )
    .bind(company_id)
    .bind(&row.extension_id)
    .bind(&row.version)
    .bind(run_id)
    .fetch_one(pool)
    .await?;
    if switched > 0 {
        return Err(ExtensionTrustError::InvocationRefused(
            "an active kill switch vetoes this invocation".into(),
        ));
    }
    Ok(())
}

async fn load_authority_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    row_id: Uuid,
) -> Result<ExtensionAuthorityDbRow, ExtensionTrustError> {
    sqlx::query_as::<_, ExtensionAuthorityDbRow>(
        r#"SELECT extension_id, version, manifest_hash,
                  status, generation_epoch, granted_capabilities, manifest
             FROM company_extensions
            WHERE id = $1 AND company_id = $2
            FOR SHARE"#,
    )
    .bind(row_id)
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(ExtensionTrustError::Db)
}

fn require_trusted_authority(row: &ExtensionAuthorityDbRow) -> Result<(), ExtensionTrustError> {
    if row.status != "trusted" {
        return Err(ExtensionTrustError::InvocationRefused(format!(
            "extension is `{}`, not trusted",
            row.status
        )));
    }
    if row.generation_epoch < 0 {
        return Err(ExtensionTrustError::InvocationRefused(
            "extension generation epoch is invalid".into(),
        ));
    }
    Ok(())
}

async fn require_no_kill_switch_tx(
    tx: &mut Transaction<'_, Postgres>,
    context: CapabilityTokenContext,
    extension_id: &str,
    version: &str,
) -> Result<(), ExtensionTrustError> {
    let switched: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM company_extension_kill_switches
           WHERE active = TRUE AND (
                 scope = 'global'
              OR (scope = 'company' AND company_id = $1)
              OR (scope = 'extension' AND company_id = $1 AND extension_id = $2)
              OR (scope = 'version' AND company_id = $1 AND extension_id = $2 AND version = $3)
              OR (scope = 'run' AND company_id = $1 AND run_id = $4)
           )"#,
    )
    .bind(context.company_id)
    .bind(extension_id)
    .bind(version)
    .bind(context.run_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(ExtensionTrustError::Db)?;
    if switched > 0 {
        return Err(ExtensionTrustError::InvocationRefused(
            "an active kill switch vetoes this capability token".into(),
        ));
    }
    Ok(())
}

async fn require_scope_tx(
    tx: &mut Transaction<'_, Postgres>,
    context: CapabilityTokenContext,
) -> Result<(), ExtensionTrustError> {
    if let Some(task_id) = context.task_id {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM tasks WHERE id = $1 AND company_id = $2)",
        )
        .bind(task_id)
        .bind(context.company_id)
        .fetch_one(&mut **tx)
        .await
        .map_err(ExtensionTrustError::Db)?;
        if !exists {
            return Err(ExtensionTrustError::InvocationRefused(
                "task scope does not belong to the token company".into(),
            ));
        }
    }
    if let Some(run_id) = context.run_id {
        let run: Option<(Option<Uuid>, String)> = sqlx::query_as(
            "SELECT task_id, status FROM agent_runs WHERE id = $1 AND company_id = $2",
        )
        .bind(run_id)
        .bind(context.company_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(ExtensionTrustError::Db)?;
        let Some((run_task_id, _status)) = run else {
            return Err(ExtensionTrustError::InvocationRefused(
                "run scope does not belong to the token company".into(),
            ));
        };
        if context.task_id.is_some() && context.task_id != run_task_id {
            return Err(ExtensionTrustError::InvocationRefused(
                "task and run scopes do not agree".into(),
            ));
        }
    }
    Ok(())
}

fn universal_manifest_for_authority(
    row: &ExtensionAuthorityDbRow,
) -> Result<ExtensionManifest, ExtensionTrustError> {
    let actual_hash = canonical_manifest_hash(&row.manifest.0);
    if actual_hash != row.manifest_hash {
        return Err(ExtensionTrustError::ManifestRejected(
            "stored manifest hash no longer matches its canonical bytes".into(),
        ));
    }
    let manifest = parse_universal_manifest(&row.manifest.0)?;
    if manifest.metadata.id != row.extension_id || manifest.metadata.version != row.version {
        return Err(ExtensionTrustError::ManifestRejected(
            "stored manifest identity does not match registry identity".into(),
        ));
    }
    Ok(manifest)
}

fn contract_error(error: ExtensionContractError) -> ExtensionTrustError {
    ExtensionTrustError::ManifestRejected(format!("capability token contract rejected: {error}"))
}

const MAX_PROVIDER_RESOLUTION_AGE: Duration = Duration::seconds(60);

fn stored_provider_authority(
    stored: &CapabilityTokenDbRow,
) -> Result<Option<ProviderResolutionAuthority>, ExtensionTrustError> {
    match (
        stored.provider_resolution_receipt_id,
        stored.rollout_id,
        stored.rollout_state_version,
    ) {
        (None, None, None) => Ok(None),
        (Some(resolution_receipt_id), Some(rollout_id), Some(rollout_state_version)) => {
            Ok(Some(ProviderResolutionAuthority {
                resolution_receipt_id,
                rollout_id,
                rollout_state_version,
            }))
        }
        _ => Err(ExtensionTrustError::InvocationRefused(
            "stored capability token has an incomplete rollout binding".into(),
        )),
    }
}

async fn require_provider_resolution_authority_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    extension_row_id: Uuid,
    authority: &ExtensionAuthorityDbRow,
    selected: ProviderResolutionAuthority,
    now: DateTime<Utc>,
    maximum_receipt_age: Option<Duration>,
    grants: &[CapabilityGrant],
) -> Result<(), ExtensionTrustError> {
    let rollout: Option<(
        String,
        i64,
        String,
        i64,
        DateTime<Utc>,
        Option<DateTime<Utc>>,
        Option<DateTime<Utc>>,
    )> = sqlx::query_as(
        r#"SELECT status, state_version, admitted_manifest_hash,
                  admitted_generation_epoch, conformance_expires_at,
                  canary_started_at, canary_ends_at
             FROM company_extension_tenant_rollouts
            WHERE company_id=$1 AND rollout_id=$2 AND extension_row_id=$3
            FOR SHARE"#,
    )
    .bind(company_id)
    .bind(selected.rollout_id)
    .bind(extension_row_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(ExtensionTrustError::Db)?;
    let Some((
        status,
        state_version,
        admitted_manifest_hash,
        admitted_generation_epoch,
        conformance_expires_at,
        canary_started_at,
        canary_ends_at,
    )) = rollout
    else {
        return Err(ExtensionTrustError::InvocationRefused(
            "selected tenant rollout no longer exists".into(),
        ));
    };
    if state_version != selected.rollout_state_version
        || admitted_manifest_hash != authority.manifest_hash
        || admitted_generation_epoch != authority.generation_epoch
        || conformance_expires_at <= now
        || !matches!(status.as_str(), "active" | "canary")
    {
        return Err(ExtensionTrustError::InvocationRefused(
            "selected tenant rollout authority is stale or disabled".into(),
        ));
    }
    if status == "canary"
        && !matches!((canary_started_at, canary_ends_at), (Some(start), Some(end)) if start <= now && end > now)
    {
        return Err(ExtensionTrustError::InvocationRefused(
            "selected tenant canary window is not active".into(),
        ));
    }

    let receipt: Option<(SqlxJson<Value>, DateTime<Utc>)> = sqlx::query_as(
        r#"SELECT payload, created_at
             FROM governance_events_stored
            WHERE company_id=$1 AND id=$2
              AND origin='system'
              AND action='extension_provider_resolution'
              AND subject_type='extension_capability'
            FOR SHARE"#,
    )
    .bind(company_id)
    .bind(selected.resolution_receipt_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(ExtensionTrustError::Db)?;
    let Some((receipt, created_at)) = receipt else {
        return Err(ExtensionTrustError::InvocationRefused(
            "provider resolution receipt is missing".into(),
        ));
    };
    if created_at > now
        || maximum_receipt_age
            .is_some_and(|maximum| now.signed_duration_since(created_at) > maximum)
    {
        return Err(ExtensionTrustError::InvocationRefused(
            "provider resolution receipt is stale".into(),
        ));
    }
    let selected_identity = receipt
        .0
        .pointer("/resolution/selected")
        .filter(|value| !value.is_null());
    if selected_identity
        .and_then(|value| value.get("extensionId"))
        .and_then(Value::as_str)
        != Some(authority.extension_id.as_str())
        || selected_identity
            .and_then(|value| value.get("extensionVersion"))
            .and_then(Value::as_str)
            != Some(authority.version.as_str())
    {
        return Err(ExtensionTrustError::InvocationRefused(
            "provider resolution receipt selected a different extension".into(),
        ));
    }
    let request = receipt.0.get("request").ok_or_else(|| {
        ExtensionTrustError::InvocationRefused(
            "provider resolution receipt has no canonical request".into(),
        )
    })?;
    let exact_grant = grants
        .first()
        .filter(|grant| grants.len() == 1 && grant.resources.len() == 1);
    let matches_request = exact_grant.is_some_and(|grant| {
        request.get("capability").and_then(Value::as_str) == Some(grant.capability.as_str())
            && request.get("effect") == serde_json::to_value(grant.effect).ok().as_ref()
            && request.get("resource") == serde_json::to_value(&grant.resources[0]).ok().as_ref()
    });
    if !matches_request {
        return Err(ExtensionTrustError::InvocationRefused(
            "capability token grant is not the exact capability/effect/resource resolved by the receipt"
                .into(),
        ));
    }
    let rollout_id = selected.rollout_id.to_string();
    let extension_row_id = extension_row_id.to_string();
    let projection_matches = receipt
        .0
        .get("authoritativeProjections")
        .and_then(Value::as_array)
        .is_some_and(|projections| {
            projections.iter().any(|projection| {
                projection.get("rolloutId").and_then(Value::as_str) == Some(rollout_id.as_str())
                    && projection
                        .get("rolloutStateVersion")
                        .and_then(Value::as_i64)
                        == Some(selected.rollout_state_version)
                    && projection.get("extensionRowId").and_then(Value::as_str)
                        == Some(extension_row_id.as_str())
            })
        });
    if !projection_matches {
        return Err(ExtensionTrustError::InvocationRefused(
            "provider resolution receipt is not bound to the selected rollout state".into(),
        ));
    }
    Ok(())
}

/// Mint a short-lived, database-bound capability token for one invocation
/// context. The token is never broader than the trusted extension's granted
/// capabilities. Every capability/effect/resource tuple is checked against
/// the stored universal manifest before the token is persisted.
pub async fn mint_capability_token(
    pool: &PgPool,
    extension_row_id: Uuid,
    context: CapabilityTokenContext,
    grants: &[CapabilityGrant],
    ttl: Duration,
) -> Result<CapabilityToken, ExtensionTrustError> {
    mint_capability_token_at(pool, extension_row_id, context, grants, ttl, Utc::now()).await
}

pub async fn mint_capability_token_at(
    pool: &PgPool,
    extension_row_id: Uuid,
    context: CapabilityTokenContext,
    grants: &[CapabilityGrant],
    ttl: Duration,
    now: DateTime<Utc>,
) -> Result<CapabilityToken, ExtensionTrustError> {
    mint_capability_token_at_with_authority(pool, extension_row_id, context, grants, ttl, now, None)
        .await
}

/// Mint on the tenant-routed path. The selected rollout and its resolution
/// receipt are re-read inside the same transaction that persists the token, so
/// a stale/quarantined/superseded provider decision cannot become authority.
pub async fn mint_tenant_capability_token(
    pool: &PgPool,
    extension_row_id: Uuid,
    context: CapabilityTokenContext,
    grants: &[CapabilityGrant],
    ttl: Duration,
    provider_authority: ProviderResolutionAuthority,
) -> Result<CapabilityToken, ExtensionTrustError> {
    mint_capability_token_at_with_authority(
        pool,
        extension_row_id,
        context,
        grants,
        ttl,
        Utc::now(),
        Some(provider_authority),
    )
    .await
}

async fn mint_capability_token_at_with_authority(
    pool: &PgPool,
    extension_row_id: Uuid,
    context: CapabilityTokenContext,
    grants: &[CapabilityGrant],
    ttl: Duration,
    now: DateTime<Utc>,
    provider_authority: Option<ProviderResolutionAuthority>,
) -> Result<CapabilityToken, ExtensionTrustError> {
    if ttl <= Duration::zero() || ttl > MAX_EXTENSION_TOKEN_LIFETIME {
        return Err(contract_error(ExtensionContractError::TokenLifetimeTooLong));
    }
    if grants.is_empty() {
        return Err(contract_error(
            ExtensionContractError::TokenHasNoCapabilities,
        ));
    }
    let mut tx = pool.begin().await.map_err(ExtensionTrustError::Db)?;
    let authority = load_authority_tx(&mut tx, context.company_id, extension_row_id).await?;
    require_trusted_authority(&authority)?;
    if let Some(provider_authority) = provider_authority {
        require_provider_resolution_authority_tx(
            &mut tx,
            context.company_id,
            extension_row_id,
            &authority,
            provider_authority,
            now,
            Some(MAX_PROVIDER_RESOLUTION_AGE),
            grants,
        )
        .await?;
    }
    require_no_kill_switch_tx(
        &mut tx,
        context,
        &authority.extension_id,
        &authority.version,
    )
    .await?;
    require_scope_tx(&mut tx, context).await?;

    let granted = string_array(&authority.granted_capabilities.0);
    if grants
        .iter()
        .any(|grant| !granted.contains(&grant.capability))
    {
        return Err(ExtensionTrustError::InvocationRefused(
            "requested capability is not granted to the extension version".into(),
        ));
    }
    let manifest = universal_manifest_for_authority(&authority)?;
    let token = CapabilityToken {
        schema: EXTENSION_TOKEN_SCHEMA.into(),
        token_id: Uuid::new_v4().to_string(),
        company_id: context.company_id,
        principal_id: context.principal_id,
        task_id: context.task_id,
        run_id: context.run_id,
        extension_id: authority.extension_id.clone(),
        extension_version: authority.version.clone(),
        grants: grants.to_vec(),
        audience: authority.extension_id.clone(),
        // SQLx writes whole microseconds. Issue exactly what both verifiers
        // will read back, truncating the deadline so it never moves later.
        issued_at: now.trunc_subsecs(6),
        expires_at: (now + ttl).trunc_subsecs(6),
        generation_epoch: authority.generation_epoch,
        delegable: false,
    };
    token
        .validate_for_manifest(&manifest, now)
        .map_err(contract_error)?;
    let token_id = Uuid::parse_str(&token.token_id).map_err(|error| {
        ExtensionTrustError::ManifestRejected(format!("generated token id is invalid: {error}"))
    })?;
    sqlx::query(
        r#"INSERT INTO company_extension_capability_tokens
           (token_id, company_id, extension_row_id, principal_id, task_id, run_id,
            extension_id, extension_version, grants, audience,
            issued_at, expires_at, generation_epoch, delegable, rollout_id,
            rollout_state_version, provider_resolution_receipt_id)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17)"#,
    )
    .bind(token_id)
    .bind(token.company_id)
    .bind(extension_row_id)
    .bind(token.principal_id)
    .bind(token.task_id)
    .bind(token.run_id)
    .bind(&token.extension_id)
    .bind(&token.extension_version)
    .bind(SqlxJson(json!(&token.grants)))
    .bind(&token.audience)
    .bind(token.issued_at)
    .bind(token.expires_at)
    .bind(token.generation_epoch)
    .bind(token.delegable)
    .bind(provider_authority.map(|authority| authority.rollout_id))
    .bind(provider_authority.map(|authority| authority.rollout_state_version))
    .bind(provider_authority.map(|authority| authority.resolution_receipt_id))
    .execute(&mut *tx)
    .await
    .map_err(ExtensionTrustError::Db)?;
    tx.commit().await.map_err(ExtensionTrustError::Db)?;
    Ok(token)
}

/// Verify a token against the durable token record and current trust state.
/// The caller supplies the authenticated context; equality is required for
/// every tenant/principal/task/run field, so a token cannot be replayed in a
/// neighboring scope.
pub async fn verify_capability_token(
    pool: &PgPool,
    context: CapabilityTokenContext,
    token: &CapabilityToken,
    now: DateTime<Utc>,
) -> Result<(), ExtensionTrustError> {
    token.validate(now).map_err(contract_error)?;
    if token.company_id != context.company_id
        || token.principal_id != context.principal_id
        || token.task_id != context.task_id
        || token.run_id != context.run_id
    {
        return Err(ExtensionTrustError::InvocationRefused(
            "capability token context does not match the authenticated invocation".into(),
        ));
    }
    let token_id = Uuid::parse_str(&token.token_id).map_err(|_| {
        ExtensionTrustError::InvocationRefused("capability token id is not a UUID".into())
    })?;
    let mut tx = pool.begin().await.map_err(ExtensionTrustError::Db)?;
    let stored = sqlx::query_as::<_, CapabilityTokenDbRow>(
        r#"SELECT token_id, company_id, extension_row_id, principal_id, task_id, run_id,
                  extension_id, extension_version, grants,
                  audience, issued_at, expires_at, generation_epoch, delegable, revoked,
                  rollout_id, rollout_state_version, provider_resolution_receipt_id
             FROM company_extension_capability_tokens
            WHERE token_id = $1 AND company_id = $2"#,
    )
    .bind(token_id)
    .bind(context.company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(ExtensionTrustError::Db)?
    .ok_or_else(|| {
        ExtensionTrustError::InvocationRefused("capability token is not registered".into())
    })?;
    if stored.revoked {
        return Err(ExtensionTrustError::InvocationRefused(
            "capability token has been revoked".into(),
        ));
    }
    let provider_authority = stored_provider_authority(&stored)?;
    let extension_row_id = stored.extension_row_id;
    let stored_token = CapabilityToken {
        schema: EXTENSION_TOKEN_SCHEMA.into(),
        token_id: stored.token_id.to_string(),
        company_id: stored.company_id,
        principal_id: stored.principal_id,
        task_id: stored.task_id,
        run_id: stored.run_id,
        extension_id: stored.extension_id,
        extension_version: stored.extension_version,
        grants: serde_json::from_value(stored.grants.0).map_err(|error| {
            ExtensionTrustError::InvocationRefused(format!(
                "stored token grants are invalid: {error}"
            ))
        })?,
        audience: stored.audience,
        issued_at: stored.issued_at,
        expires_at: stored.expires_at,
        generation_epoch: stored.generation_epoch,
        delegable: stored.delegable,
    };
    if &stored_token != token {
        return Err(ExtensionTrustError::InvocationRefused(
            "capability token does not match its registered record".into(),
        ));
    }
    let authority = load_authority_tx(&mut tx, context.company_id, extension_row_id).await?;
    require_trusted_authority(&authority)?;
    if authority.generation_epoch != token.generation_epoch {
        return Err(ExtensionTrustError::InvocationRefused(
            "capability token generation epoch is stale".into(),
        ));
    }
    if let Some(provider_authority) = provider_authority {
        require_provider_resolution_authority_tx(
            &mut tx,
            context.company_id,
            extension_row_id,
            &authority,
            provider_authority,
            now,
            None,
            &token.grants,
        )
        .await?;
    }
    require_no_kill_switch_tx(
        &mut tx,
        context,
        &authority.extension_id,
        &authority.version,
    )
    .await?;
    require_scope_tx(&mut tx, context).await?;
    let granted = string_array(&authority.granted_capabilities.0);
    if token
        .grants
        .iter()
        .any(|grant| !granted.contains(&grant.capability))
    {
        return Err(ExtensionTrustError::InvocationRefused(
            "capability token grant is no longer present".into(),
        ));
    }
    let manifest = universal_manifest_for_authority(&authority)?;
    token
        .validate_for_manifest(&manifest, now)
        .map_err(contract_error)?;
    tx.commit().await.map_err(ExtensionTrustError::Db)?;
    Ok(())
}

/// Transaction-bound verification for mutation paths. This repeats the wire
/// and durable-row comparison while holding shared locks on the token and
/// extension authority, then rechecks scope, trust, grants, and kill switches
/// before the caller writes its domain row and receipt.
pub async fn verify_capability_token_tx(
    tx: &mut Transaction<'_, Postgres>,
    extension_row_id: Uuid,
    context: CapabilityTokenContext,
    token: &CapabilityToken,
    now: DateTime<Utc>,
) -> Result<(), ExtensionTrustError> {
    token.validate(now).map_err(contract_error)?;
    if token.company_id != context.company_id
        || token.principal_id != context.principal_id
        || token.task_id != context.task_id
        || token.run_id != context.run_id
    {
        return Err(ExtensionTrustError::InvocationRefused(
            "capability token context does not match the authenticated invocation".into(),
        ));
    }
    let token_id = Uuid::parse_str(&token.token_id).map_err(|_| {
        ExtensionTrustError::InvocationRefused("capability token id is not a UUID".into())
    })?;
    let stored = sqlx::query_as::<_, CapabilityTokenDbRow>(
        r#"SELECT token_id, company_id, extension_row_id, principal_id, task_id, run_id,
                  extension_id, extension_version, grants, audience, issued_at,
                  expires_at, generation_epoch, delegable, revoked, rollout_id,
                  rollout_state_version, provider_resolution_receipt_id
             FROM company_extension_capability_tokens
            WHERE token_id=$1 AND company_id=$2
            FOR SHARE"#,
    )
    .bind(token_id)
    .bind(context.company_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(ExtensionTrustError::Db)?
    .ok_or_else(|| {
        ExtensionTrustError::InvocationRefused("capability token is not registered".into())
    })?;
    if stored.extension_row_id != extension_row_id || stored.revoked {
        return Err(ExtensionTrustError::InvocationRefused(
            "capability token authority row is mismatched or revoked".into(),
        ));
    }
    let provider_authority = stored_provider_authority(&stored)?;
    let stored_token = CapabilityToken {
        schema: EXTENSION_TOKEN_SCHEMA.into(),
        token_id: stored.token_id.to_string(),
        company_id: stored.company_id,
        principal_id: stored.principal_id,
        task_id: stored.task_id,
        run_id: stored.run_id,
        extension_id: stored.extension_id,
        extension_version: stored.extension_version,
        grants: serde_json::from_value(stored.grants.0).map_err(|error| {
            ExtensionTrustError::InvocationRefused(format!(
                "stored token grants are invalid: {error}"
            ))
        })?,
        audience: stored.audience,
        issued_at: stored.issued_at,
        expires_at: stored.expires_at,
        generation_epoch: stored.generation_epoch,
        delegable: stored.delegable,
    };
    if &stored_token != token {
        return Err(ExtensionTrustError::InvocationRefused(
            "capability token does not match its registered record".into(),
        ));
    }
    let authority = load_authority_tx(tx, context.company_id, extension_row_id).await?;
    require_trusted_authority(&authority)?;
    if authority.extension_id != token.extension_id
        || authority.version != token.extension_version
        || authority.generation_epoch != token.generation_epoch
    {
        return Err(ExtensionTrustError::InvocationRefused(
            "capability token extension identity or generation is stale".into(),
        ));
    }
    if let Some(provider_authority) = provider_authority {
        require_provider_resolution_authority_tx(
            tx,
            context.company_id,
            extension_row_id,
            &authority,
            provider_authority,
            now,
            None,
            &token.grants,
        )
        .await?;
    }
    require_no_kill_switch_tx(tx, context, &authority.extension_id, &authority.version).await?;
    require_scope_tx(tx, context).await?;
    let granted = string_array(&authority.granted_capabilities.0);
    if token
        .grants
        .iter()
        .any(|grant| !granted.contains(&grant.capability))
    {
        return Err(ExtensionTrustError::InvocationRefused(
            "capability token grant is no longer present".into(),
        ));
    }
    let manifest = universal_manifest_for_authority(&authority)?;
    token
        .validate_for_manifest(&manifest, now)
        .map_err(contract_error)
}

/// Revoke one token in its tenant. Callers must wrap this decision in the
/// normal Company OS mutation-admission and receipt path.
pub async fn revoke_capability_token(
    pool: &PgPool,
    company_id: Uuid,
    token_id: Uuid,
) -> Result<bool, ExtensionTrustError> {
    let result = sqlx::query(
        r#"UPDATE company_extension_capability_tokens
              SET revoked = TRUE, revoked_at = now()
            WHERE token_id = $1 AND company_id = $2 AND revoked = FALSE"#,
    )
    .bind(token_id)
    .bind(company_id)
    .execute(pool)
    .await
    .map_err(ExtensionTrustError::Db)?;
    Ok(result.rows_affected() == 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ($1, $1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company")
    }

    fn signing_key() -> SigningKey {
        SigningKey::from_bytes(&[7_u8; 32])
    }

    fn manifest(signed: bool) -> Value {
        let mut m = json!({
            "extension_id": "ext.demo",
            "version": "1.0.0",
            "publisher": "acme",
            "capabilities": ["tool:read", "http:get"],
            "provenance": { "repo": "github.com/acme/demo" }
        });
        if signed {
            m["signer"] = json!("acme-signing-key");
            let signature = signing_key().sign(&canonical_manifest_bytes(&m));
            m["signature"] = json!(BASE64.encode(signature.to_bytes()));
        }
        m
    }

    fn universal_manifest() -> Value {
        json!({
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
                "capabilities": [
                    {
                        "id": "crm.customer.read",
                        "effect": "read_only",
                        "idempotencyRequired": false,
                        "verificationRequired": false
                    },
                    {
                        "id": "crm.customer.update",
                        "effect": "external_mutation",
                        "idempotencyRequired": true,
                        "verificationRequired": true
                    }
                ],
                "permissions": {
                    "network": ["api.salesforce.com"],
                    "secrets": ["salesforce.oauth"],
                    "companyScopes": ["customer:read", "customer:write"]
                },
                "governance": {
                    "dryRun": true,
                    "humanApproval": "policy_controlled",
                    "idempotency": "required",
                    "verification": "required",
                    "receipts": true
                }
            }
        })
    }

    fn trusted_public_key() -> String {
        BASE64.encode(signing_key().verifying_key().as_bytes())
    }

    #[test]
    fn canonical_hash_ignores_signature_and_key_order() {
        let signed = manifest(true);
        let unsigned = manifest(false);
        assert_eq!(
            canonical_manifest_hash(&signed),
            canonical_manifest_hash(&unsigned),
            "signature/checksum/signer fields are excluded from identity"
        );
        let mut tampered = manifest(true);
        tampered["capabilities"] = json!(["tool:read", "fs:write"]);
        assert_ne!(
            canonical_manifest_hash(&signed),
            canonical_manifest_hash(&tampered)
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn installation_never_grants_trust_and_full_lifecycle_works(pool: PgPool) {
        let company = seed_company(&pool, "ext-lifecycle").await;
        let m = manifest(true);
        let hash = canonical_manifest_hash(&m);
        let public_key = trusted_public_key();
        let signers = [TrustedSigner {
            signer: "acme-signing-key",
            public_key_base64: &public_key,
        }];
        let row = register_extension(&pool, company, &m, &hash, true, &signers)
            .await
            .expect("register");
        assert_eq!(row.status, "staged", "installation stages, never trusts");

        // staged extension cannot be invoked.
        let refused =
            authorize_invocation(&pool, company, row.id, row.generation_epoch, None).await;
        assert!(matches!(
            refused,
            Err(ExtensionTrustError::InvocationRefused(_))
        ));

        // staged -> trusted directly is illegal.
        let skip = transition_extension(&pool, company, row.id, "trusted", Some("op")).await;
        assert!(matches!(
            skip,
            Err(ExtensionTrustError::InvalidTransition { .. })
        ));

        // staged -> reviewed -> trusted (ack required).
        let reviewed = transition_extension(&pool, company, row.id, "reviewed", None)
            .await
            .expect("review");
        let no_ack = transition_extension(&pool, company, row.id, "trusted", None).await;
        assert!(matches!(
            no_ack,
            Err(ExtensionTrustError::InvalidTransition { .. })
        ));
        let trusted =
            transition_extension(&pool, company, row.id, "trusted", Some("operator@acme"))
                .await
                .expect("trust");
        assert_eq!(trusted.status, "trusted");
        assert_eq!(trusted.generation_epoch, reviewed.generation_epoch + 1);

        // Invocation with the current epoch succeeds; a stale epoch is refused.
        authorize_invocation(&pool, company, row.id, trusted.generation_epoch, None)
            .await
            .expect("invoke");
        let stale =
            authorize_invocation(&pool, company, row.id, trusted.generation_epoch - 1, None).await;
        assert!(matches!(
            stale,
            Err(ExtensionTrustError::InvocationRefused(_))
        ));

        // Quarantine bumps the epoch and vetoes invocation.
        let quarantined = transition_extension(&pool, company, row.id, "quarantined", None)
            .await
            .expect("quarantine");
        let refused =
            authorize_invocation(&pool, company, row.id, quarantined.generation_epoch, None).await;
        assert!(matches!(
            refused,
            Err(ExtensionTrustError::InvocationRefused(_))
        ));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn unsigned_tampered_unknown_signer_and_drifted_manifests_are_rejected(pool: PgPool) {
        let company = seed_company(&pool, "ext-reject").await;
        // Unsigned in production mode.
        let unsigned = manifest(false);
        let hash = canonical_manifest_hash(&unsigned);
        let public_key = trusted_public_key();
        let signers = [TrustedSigner {
            signer: "acme-signing-key",
            public_key_base64: &public_key,
        }];
        let refused = register_extension(&pool, company, &unsigned, &hash, true, &signers).await;
        assert!(matches!(
            refused,
            Err(ExtensionTrustError::ManifestRejected(_))
        ));

        // Tampered: expected hash disagrees with canonical bytes.
        let signed = manifest(true);
        let refused = register_extension(&pool, company, &signed, "deadbeef", true, &signers).await;
        assert!(matches!(
            refused,
            Err(ExtensionTrustError::ManifestRejected(_))
        ));

        // Recomputing the public hash after modifying signed content does not
        // make the old detached signature valid.
        let mut signature_tampered = signed.clone();
        signature_tampered["capabilities"] = json!(["tool:read", "fs:write"]);
        let recomputed_hash = canonical_manifest_hash(&signature_tampered);
        let refused = register_extension(
            &pool,
            company,
            &signature_tampered,
            &recomputed_hash,
            true,
            &signers,
        )
        .await;
        assert!(matches!(
            refused,
            Err(ExtensionTrustError::ManifestRejected(_))
        ));

        let mut malformed_signature = signed.clone();
        malformed_signature["signature"] = json!("not-base64***");
        let hash = canonical_manifest_hash(&malformed_signature);
        let refused =
            register_extension(&pool, company, &malformed_signature, &hash, true, &signers).await;
        assert!(matches!(
            refused,
            Err(ExtensionTrustError::ManifestRejected(_))
        ));

        // Unknown signer.
        let hash = canonical_manifest_hash(&signed);
        let refused = register_extension(
            &pool,
            company,
            &signed,
            &hash,
            true,
            &[TrustedSigner {
                signer: "someone-else",
                public_key_base64: &public_key,
            }],
        )
        .await;
        assert!(matches!(
            refused,
            Err(ExtensionTrustError::ManifestRejected(_))
        ));

        // Schema drift: required field missing.
        let mut drifted = manifest(true);
        drifted.as_object_mut().unwrap().remove("publisher");
        let hash = canonical_manifest_hash(&drifted);
        let refused = register_extension(&pool, company, &drifted, &hash, true, &signers).await;
        assert!(matches!(
            refused,
            Err(ExtensionTrustError::ManifestRejected(_))
        ));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn grants_are_bounded_by_requests_and_identity_is_immutable(pool: PgPool) {
        let company = seed_company(&pool, "ext-grants").await;
        let m = manifest(true);
        let hash = canonical_manifest_hash(&m);
        let public_key = trusted_public_key();
        let signers = [TrustedSigner {
            signer: "acme-signing-key",
            public_key_base64: &public_key,
        }];
        let row = register_extension(&pool, company, &m, &hash, true, &signers)
            .await
            .expect("register");

        grant_capabilities(&pool, company, row.id, &["tool:read"])
            .await
            .expect("subset grant");
        let excess = grant_capabilities(&pool, company, row.id, &["fs:write"]).await;
        assert!(matches!(
            excess,
            Err(ExtensionTrustError::ManifestRejected(_))
        ));

        // Identity is immutable at the schema level.
        let mutate = sqlx::query("UPDATE company_extensions SET version = '9.9.9' WHERE id = $1")
            .bind(row.id)
            .execute(&pool)
            .await;
        assert!(mutate.is_err(), "identity mutation must be refused");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn kill_switches_veto_at_every_scope(pool: PgPool) {
        let company = seed_company(&pool, "ext-kill").await;
        let m = manifest(true);
        let hash = canonical_manifest_hash(&m);
        let public_key = trusted_public_key();
        let signers = [TrustedSigner {
            signer: "acme-signing-key",
            public_key_base64: &public_key,
        }];
        let row = register_extension(&pool, company, &m, &hash, true, &signers)
            .await
            .expect("register");
        transition_extension(&pool, company, row.id, "reviewed", None)
            .await
            .unwrap();
        let trusted = transition_extension(&pool, company, row.id, "trusted", Some("op"))
            .await
            .unwrap();

        // Baseline: invocable.
        authorize_invocation(&pool, company, row.id, trusted.generation_epoch, None)
            .await
            .expect("invoke");

        for (scope, ext, ver, use_run) in [
            ("global", None::<&str>, None::<&str>, false),
            ("company", None, None, false),
            ("extension", Some("ext.demo"), None, false),
            ("version", Some("ext.demo"), Some("1.0.0"), false),
            ("run", None, None, true),
        ] {
            let run_id = use_run.then(Uuid::new_v4);
            let switch_id: Uuid = sqlx::query_scalar(
                r#"INSERT INTO company_extension_kill_switches
                   (company_id, scope, extension_id, version, run_id, reason)
                   VALUES ($1, $2, $3, $4, $5, 'test') RETURNING id"#,
            )
            .bind((scope != "global").then_some(company))
            .bind(scope)
            .bind(ext)
            .bind(ver)
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .expect("switch");

            let refused =
                authorize_invocation(&pool, company, row.id, trusted.generation_epoch, run_id)
                    .await;
            assert!(
                matches!(refused, Err(ExtensionTrustError::InvocationRefused(_))),
                "{scope} kill switch must veto"
            );

            sqlx::query("UPDATE company_extension_kill_switches SET active = FALSE WHERE id = $1")
                .bind(switch_id)
                .execute(&pool)
                .await
                .expect("deactivate");
        }

        // All switches off: invocable again.
        authorize_invocation(&pool, company, row.id, trusted.generation_epoch, None)
            .await
            .expect("invoke after deactivation");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn universal_registry_and_database_bound_tokens_follow_trust_and_scope(pool: PgPool) {
        let company = seed_company(&pool, "ext-universal-token").await;
        let m = universal_manifest();
        let hash = canonical_manifest_hash(&m);
        let row = register_extension(&pool, company, &m, &hash, false, &[])
            .await
            .expect("universal manifest registers");

        let entries = list_registry(&pool, company, None, None, 10)
            .await
            .expect("registry list");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].extension_id, "acme.salesforce");
        assert_eq!(
            entries[0].manifest["apiVersion"],
            "hsm.extension.manifest.v1"
        );

        grant_capabilities(
            &pool,
            company,
            row.id,
            &["crm.customer.read", "crm.customer.update"],
        )
        .await
        .expect("grant requested universal capabilities");
        transition_extension(&pool, company, row.id, "reviewed", None)
            .await
            .expect("review");
        let trusted = transition_extension(&pool, company, row.id, "trusted", Some("operator"))
            .await
            .expect("trust");

        let context = CapabilityTokenContext {
            company_id: company,
            principal_id: Uuid::new_v4(),
            task_id: None,
            run_id: None,
        };
        // Exercise sub-microsecond clocks even on hosts with lower resolution.
        let now = chrono::SubsecRound::trunc_subsecs(Utc::now(), 6) + Duration::nanoseconds(789);
        let token = mint_capability_token_at(
            &pool,
            row.id,
            context,
            &[CapabilityGrant {
                capability: "crm.customer.read".into(),
                effect: hsm_api_contract::extension::EffectClass::ReadOnly,
                resources: vec![hsm_api_contract::extension::ExtensionResourceScope::Invocation],
            }],
            Duration::minutes(5),
            now,
        )
        .await
        .expect("mint token");
        assert_eq!(token.generation_epoch, trusted.generation_epoch);
        verify_capability_token(&pool, context, &token, now)
            .await
            .expect("fresh token verifies");

        assert!(token.expires_at <= now + Duration::minutes(5));
        let mut altered_time = token.clone();
        altered_time.expires_at -= Duration::nanoseconds(1);
        assert!(matches!(
            verify_capability_token(&pool, context, &altered_time, now).await,
            Err(ExtensionTrustError::InvocationRefused(_))
        ));

        let mut forged = token.clone();
        forged.grants[0].capability = "crm.customer.update".into();
        assert!(matches!(
            verify_capability_token(&pool, context, &forged, now).await,
            Err(ExtensionTrustError::InvocationRefused(_))
        ));

        let token_id = Uuid::parse_str(&token.token_id).expect("token uuid");
        assert!(revoke_capability_token(&pool, company, token_id)
            .await
            .expect("revoke token"));
        assert!(matches!(
            verify_capability_token(&pool, context, &token, now).await,
            Err(ExtensionTrustError::InvocationRefused(_))
        ));
    }
}
