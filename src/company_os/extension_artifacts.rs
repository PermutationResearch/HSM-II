//! Capability-scoped extension artifact pointers.
//!
//! The existing `company_blob_artifacts` table owns the object-store pointer.
//! This module adds the extension namespace, digest, and lifecycle projection
//! without handing an extension an object-store credential or filesystem path.
//! Registration and deletion are receipt-backed and tenant-bound; deletion is
//! a tombstone of the extension pointer, leaving physical object garbage
//! collection to a separate retention-controlled process.

use chrono::{DateTime, Utc};
use hsm_api_contract::extension::{
    CapabilityToken, EffectClass, ExtensionResourceScope, canonical_json_bytes,
};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use super::extension_trust::{
    CapabilityTokenContext, ExtensionTrustError, verify_capability_token,
    verify_capability_token_tx,
};

pub const ARTIFACT_READ_CAPABILITY: &str = "artifact:read";
pub const ARTIFACT_WRITE_CAPABILITY: &str = "artifact:write";
pub const ARTIFACT_DELETE_CAPABILITY: &str = "artifact:delete";
pub const ARTIFACT_RESOURCE_TYPE: &str = "extension_artifact";
pub const ARTIFACT_NAMESPACE_RESOURCE_TYPE: &str = "extension_artifact_namespace";
pub const ARTIFACT_ID_RESOURCE_TYPE: &str = "extension_artifact_id";
pub const MAX_ARTIFACT_NAMESPACE_BYTES: usize = 128;
pub const MAX_ARTIFACT_NAME_BYTES: usize = 256;
pub const MAX_ARTIFACT_MEDIA_TYPE_BYTES: usize = 256;
pub const MAX_ARTIFACT_METADATA_BYTES: usize = 64 * 1024;
pub const MAX_ARTIFACT_SIZE_BYTES: i64 = 256 * 1024 * 1024;

#[derive(Debug)]
pub enum ExtensionArtifactError {
    Db(sqlx::Error),
    Refused(String),
    Invalid(String),
    Conflict(String),
}

impl std::fmt::Display for ExtensionArtifactError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Db(error) => write!(f, "extension artifact database error: {error}"),
            Self::Refused(reason) => write!(f, "extension artifact refused: {reason}"),
            Self::Invalid(reason) => write!(f, "extension artifact invalid: {reason}"),
            Self::Conflict(reason) => write!(f, "extension artifact conflict: {reason}"),
        }
    }
}

impl std::error::Error for ExtensionArtifactError {}

impl From<sqlx::Error> for ExtensionArtifactError {
    fn from(error: sqlx::Error) -> Self {
        Self::Db(error)
    }
}

impl From<ExtensionTrustError> for ExtensionArtifactError {
    fn from(error: ExtensionTrustError) -> Self {
        Self::Refused(error.to_string())
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionArtifactEntry {
    pub artifact_id: Uuid,
    pub company_id: Uuid,
    pub extension_id: String,
    pub namespace: String,
    pub artifact_name: String,
    pub extension_version: String,
    pub blob_artifact_id: Uuid,
    pub media_type: String,
    pub content_digest: String,
    pub size_bytes: i64,
    pub metadata: Value,
    pub created_at: DateTime<Utc>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub deletion_receipt_id: Option<Uuid>,
}

#[derive(Debug, sqlx::FromRow)]
struct ExtensionArtifactDbRow {
    artifact_id: Uuid,
    company_id: Uuid,
    extension_id: String,
    namespace: String,
    artifact_name: String,
    extension_version: String,
    blob_artifact_id: Uuid,
    media_type: String,
    content_digest: String,
    size_bytes: i64,
    metadata: SqlxJson<Value>,
    created_at: DateTime<Utc>,
    deleted_at: Option<DateTime<Utc>>,
    deletion_receipt_id: Option<Uuid>,
}

fn artifact_entry(row: ExtensionArtifactDbRow) -> ExtensionArtifactEntry {
    ExtensionArtifactEntry {
        artifact_id: row.artifact_id,
        company_id: row.company_id,
        extension_id: row.extension_id,
        namespace: row.namespace,
        artifact_name: row.artifact_name,
        extension_version: row.extension_version,
        blob_artifact_id: row.blob_artifact_id,
        media_type: row.media_type,
        content_digest: row.content_digest,
        size_bytes: row.size_bytes,
        metadata: row.metadata.0,
        created_at: row.created_at,
        deleted_at: row.deleted_at,
        deletion_receipt_id: row.deletion_receipt_id,
    }
}

fn validate_segment(
    field: &'static str,
    value: &str,
    max_bytes: usize,
) -> Result<(), ExtensionArtifactError> {
    if value.is_empty() || value.len() > max_bytes {
        return Err(ExtensionArtifactError::Invalid(format!(
            "{field} must be 1..={max_bytes} bytes"
        )));
    }
    if !value.bytes().all(|byte| {
        byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b':' | b'/')
    }) {
        return Err(ExtensionArtifactError::Invalid(format!(
            "{field} contains unsupported characters"
        )));
    }
    Ok(())
}

fn validate_artifact_address(
    namespace: &str,
    artifact_name: &str,
) -> Result<(), ExtensionArtifactError> {
    validate_segment("namespace", namespace, MAX_ARTIFACT_NAMESPACE_BYTES)?;
    validate_segment("artifact name", artifact_name, MAX_ARTIFACT_NAME_BYTES)
}

fn normalize_digest(content_digest: &str) -> Result<String, ExtensionArtifactError> {
    let Some(hex) = content_digest.strip_prefix("sha256:") else {
        return Err(ExtensionArtifactError::Invalid(
            "content digest must use the sha256:<64 hex> form".into(),
        ));
    };
    if hex.len() != 64 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(ExtensionArtifactError::Invalid(
            "content digest must use the sha256:<64 hex> form".into(),
        ));
    }
    Ok(format!("sha256:{}", hex.to_ascii_lowercase()))
}

fn validate_metadata(metadata: &Value) -> Result<(), ExtensionArtifactError> {
    if !metadata.is_object() {
        return Err(ExtensionArtifactError::Invalid(
            "artifact metadata must be a JSON object".into(),
        ));
    }
    if canonical_json_bytes(metadata).len() > MAX_ARTIFACT_METADATA_BYTES {
        return Err(ExtensionArtifactError::Invalid(format!(
            "artifact metadata exceeds {MAX_ARTIFACT_METADATA_BYTES} canonical bytes"
        )));
    }
    Ok(())
}

fn validate_artifact_size(size_bytes: i64) -> Result<(), ExtensionArtifactError> {
    if !(0..=MAX_ARTIFACT_SIZE_BYTES).contains(&size_bytes) {
        return Err(ExtensionArtifactError::Invalid(format!(
            "artifact size must be between 0 and {MAX_ARTIFACT_SIZE_BYTES} bytes"
        )));
    }
    Ok(())
}

fn artifact_resource(namespace: &str, artifact_name: &str) -> ExtensionResourceScope {
    ExtensionResourceScope::Exact {
        resource_type: ARTIFACT_RESOURCE_TYPE.into(),
        resource_id: format!("{namespace}/{artifact_name}"),
    }
}

fn artifact_namespace_resource(namespace: &str) -> ExtensionResourceScope {
    ExtensionResourceScope::Exact {
        resource_type: ARTIFACT_NAMESPACE_RESOURCE_TYPE.into(),
        resource_id: namespace.into(),
    }
}

fn artifact_id_resource(artifact_id: Uuid) -> ExtensionResourceScope {
    ExtensionResourceScope::Exact {
        resource_type: ARTIFACT_ID_RESOURCE_TYPE.into(),
        resource_id: artifact_id.to_string(),
    }
}

fn require_resource(
    token: &CapabilityToken,
    capability: &str,
    effect: EffectClass,
    resource: &ExtensionResourceScope,
) -> Result<(), ExtensionArtifactError> {
    if token.authorizes(capability, effect, resource) {
        Ok(())
    } else {
        Err(ExtensionArtifactError::Refused(format!(
            "capability token does not grant `{capability}` for the requested resource"
        )))
    }
}

async fn authorize_artifact(
    pool: &PgPool,
    context: CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    capability: &str,
    effect: EffectClass,
    resource: &ExtensionResourceScope,
) -> Result<(), ExtensionArtifactError> {
    require_resource(token, capability, effect, resource)?;
    verify_capability_token(pool, context, token, Utc::now()).await?;
    let row_matches: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_extensions WHERE id=$1 AND company_id=$2 AND extension_id=$3 AND version=$4)",
    )
    .bind(extension_row_id)
    .bind(context.company_id)
    .bind(&token.extension_id)
    .bind(&token.extension_version)
    .fetch_one(pool)
    .await?;
    if !row_matches {
        return Err(ExtensionArtifactError::Refused(
            "capability token extension identity does not match artifact row".into(),
        ));
    }
    Ok(())
}

async fn authorize_artifact_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    context: CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    capability: &str,
    effect: EffectClass,
    resource: &ExtensionResourceScope,
) -> Result<(), ExtensionArtifactError> {
    verify_capability_token_tx(tx, extension_row_id, context, token, Utc::now()).await?;
    require_resource(token, capability, effect, resource)?;
    Ok(())
}

async fn append_artifact_receipt(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    artifact_id: Uuid,
    token: &CapabilityToken,
    action: &str,
    content_digest: &str,
    size_bytes: i64,
) -> Result<Uuid, ExtensionArtifactError> {
    let receipt_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO governance_events
               (company_id, actor, action, subject_type, subject_id, payload)
           VALUES ($1, 'extension_host', $2, 'company_extension_artifact', $3, $4)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(action)
    .bind(artifact_id.to_string())
    .bind(json!({
        "schema": "hsm.company_os.extension_artifact_receipt.v1",
        "token_id": token.token_id,
        "extension_id": token.extension_id,
        "extension_version": token.extension_version,
        "artifact_id": artifact_id,
        "content_digest": content_digest,
        "size_bytes": size_bytes,
        "content_excluded": true,
    }))
    .fetch_one(&mut **tx)
    .await?;
    Ok(receipt_id)
}

/// Register a tenant-owned blob index row in an extension namespace.
/// Registration is digest-idempotent: a live pointer with the same digest is
/// returned only when its identity and metadata agree; otherwise the call
/// fails closed instead of silently relabeling an existing artifact.
#[allow(clippy::too_many_arguments)]
pub async fn register_artifact(
    pool: &PgPool,
    context: CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    namespace: &str,
    artifact_name: &str,
    blob_artifact_id: Uuid,
    media_type: &str,
    content_digest: &str,
    size_bytes: i64,
    metadata: Value,
) -> Result<ExtensionArtifactEntry, ExtensionArtifactError> {
    validate_artifact_address(namespace, artifact_name)?;
    if media_type.is_empty()
        || media_type.len() > MAX_ARTIFACT_MEDIA_TYPE_BYTES
        || media_type.bytes().any(|byte| byte.is_ascii_control())
    {
        return Err(ExtensionArtifactError::Invalid(
            "media type must be a bounded non-control string".into(),
        ));
    }
    let content_digest = normalize_digest(content_digest)?;
    validate_artifact_size(size_bytes)?;
    validate_metadata(&metadata)?;
    let resource = artifact_resource(namespace, artifact_name);
    authorize_artifact(
        pool,
        context,
        extension_row_id,
        token,
        ARTIFACT_WRITE_CAPABILITY,
        EffectClass::LocalArtifact,
        &resource,
    )
    .await?;

    let mut tx = pool.begin().await?;
    authorize_artifact_tx(
        &mut tx,
        context,
        extension_row_id,
        token,
        ARTIFACT_WRITE_CAPABILITY,
        EffectClass::LocalArtifact,
        &resource,
    )
    .await?;
    let blob = sqlx::query_as::<_, (i32, Option<String>)>(
        "SELECT byte_size, content_type FROM company_blob_artifacts WHERE id=$1 AND company_id=$2 FOR SHARE",
    )
    .bind(blob_artifact_id)
    .bind(context.company_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| {
        ExtensionArtifactError::Refused(
            "blob artifact does not exist in the authenticated company".into(),
        )
    })?;
    if i64::from(blob.0) != size_bytes {
        return Err(ExtensionArtifactError::Invalid(format!(
            "declared artifact size {size_bytes} does not match blob index size {}",
            blob.0
        )));
    }
    if let Some(indexed_type) = blob.1.as_deref() {
        if indexed_type != media_type {
            return Err(ExtensionArtifactError::Invalid(
                "declared media type does not match blob index".into(),
            ));
        }
    }

    let artifact_id = Uuid::new_v4();
    let inserted = sqlx::query_as::<_, ExtensionArtifactDbRow>(
        r#"INSERT INTO company_extension_artifacts
               (artifact_id, company_id, extension_id, namespace, artifact_name,
                extension_row_id, extension_version, blob_artifact_id, media_type,
                content_digest, size_bytes, metadata)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)
           ON CONFLICT (company_id, extension_id, namespace, content_digest)
               WHERE deleted_at IS NULL
           DO NOTHING
           RETURNING artifact_id, company_id, extension_id, namespace, artifact_name,
                     extension_version, blob_artifact_id, media_type, content_digest,
                     size_bytes, metadata, created_at, deleted_at, deletion_receipt_id"#,
    )
    .bind(artifact_id)
    .bind(context.company_id)
    .bind(&token.extension_id)
    .bind(namespace)
    .bind(artifact_name)
    .bind(extension_row_id)
    .bind(&token.extension_version)
    .bind(blob_artifact_id)
    .bind(media_type)
    .bind(&content_digest)
    .bind(size_bytes)
    .bind(SqlxJson(metadata.clone()))
    .fetch_optional(&mut *tx)
    .await?;

    let row = if let Some(row) = inserted {
        let _receipt_id = append_artifact_receipt(
            &mut tx,
            context.company_id,
            artifact_id,
            token,
            "authored_extension_artifact_registered",
            &content_digest,
            size_bytes,
        )
        .await?;
        row
    } else {
        let row = sqlx::query_as::<_, ExtensionArtifactDbRow>(
            r#"SELECT artifact_id, company_id, extension_id, namespace, artifact_name,
                      extension_version, blob_artifact_id, media_type, content_digest,
                      size_bytes, metadata, created_at, deleted_at, deletion_receipt_id
                 FROM company_extension_artifacts
                WHERE company_id=$1 AND extension_id=$2 AND namespace=$3
                  AND content_digest=$4 AND deleted_at IS NULL
                FOR SHARE"#,
        )
        .bind(context.company_id)
        .bind(&token.extension_id)
        .bind(namespace)
        .bind(&content_digest)
        .fetch_one(&mut *tx)
        .await?;
        let same_identity = row.artifact_name == artifact_name
            && row.extension_version == token.extension_version
            && row.blob_artifact_id == blob_artifact_id
            && row.media_type == media_type
            && row.size_bytes == size_bytes
            && row.metadata.0 == metadata;
        if !same_identity {
            return Err(ExtensionArtifactError::Conflict(
                "content digest is already registered with different artifact metadata".into(),
            ));
        }
        row
    };
    tx.commit().await?;
    Ok(artifact_entry(row))
}

/// List live artifact pointers in one extension namespace.
pub async fn list_artifacts(
    pool: &PgPool,
    context: CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    namespace: &str,
    limit: i64,
) -> Result<Vec<ExtensionArtifactEntry>, ExtensionArtifactError> {
    validate_segment("namespace", namespace, MAX_ARTIFACT_NAMESPACE_BYTES)?;
    let resource = artifact_namespace_resource(namespace);
    authorize_artifact(
        pool,
        context,
        extension_row_id,
        token,
        ARTIFACT_READ_CAPABILITY,
        EffectClass::ReadOnly,
        &resource,
    )
    .await?;
    let rows = sqlx::query_as::<_, ExtensionArtifactDbRow>(
        r#"SELECT artifact_id, company_id, extension_id, namespace, artifact_name,
                  extension_version, blob_artifact_id, media_type, content_digest,
                  size_bytes, metadata, created_at, deleted_at, deletion_receipt_id
             FROM company_extension_artifacts
            WHERE company_id=$1 AND extension_id=$2 AND namespace=$3
              AND deleted_at IS NULL
            ORDER BY created_at DESC, artifact_id
            LIMIT $4"#,
    )
    .bind(context.company_id)
    .bind(&token.extension_id)
    .bind(namespace)
    .bind(limit.clamp(1, 500))
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(artifact_entry).collect())
}

/// Soft-delete one extension artifact pointer and bind the receipt ID to the
/// tombstone. The underlying blob index/object remains for retention/GC.
pub async fn delete_artifact(
    pool: &PgPool,
    context: CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    artifact_id: Uuid,
) -> Result<ExtensionArtifactEntry, ExtensionArtifactError> {
    let resource = artifact_id_resource(artifact_id);
    authorize_artifact(
        pool,
        context,
        extension_row_id,
        token,
        ARTIFACT_DELETE_CAPABILITY,
        EffectClass::LocalArtifact,
        &resource,
    )
    .await?;
    let mut tx = pool.begin().await?;
    authorize_artifact_tx(
        &mut tx,
        context,
        extension_row_id,
        token,
        ARTIFACT_DELETE_CAPABILITY,
        EffectClass::LocalArtifact,
        &resource,
    )
    .await?;
    let current = sqlx::query_as::<_, ExtensionArtifactDbRow>(
        r#"SELECT artifact_id, company_id, extension_id, namespace, artifact_name,
                  extension_version, blob_artifact_id, media_type, content_digest,
                  size_bytes, metadata, created_at, deleted_at, deletion_receipt_id
             FROM company_extension_artifacts
            WHERE artifact_id=$1 AND company_id=$2 AND extension_id=$3
              AND deleted_at IS NULL
            FOR UPDATE"#,
    )
    .bind(artifact_id)
    .bind(context.company_id)
    .bind(&token.extension_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| {
        ExtensionArtifactError::Conflict(
            "artifact is missing, already deleted, or belongs to another extension".into(),
        )
    })?;
    if current.extension_version != token.extension_version {
        return Err(ExtensionArtifactError::Refused(
            "artifact version does not match the authenticated extension token".into(),
        ));
    }
    let receipt_id = append_artifact_receipt(
        &mut tx,
        context.company_id,
        artifact_id,
        token,
        "authored_extension_artifact_deleted",
        &current.content_digest,
        current.size_bytes,
    )
    .await?;
    let row = sqlx::query_as::<_, ExtensionArtifactDbRow>(
        r#"UPDATE company_extension_artifacts
              SET deleted_at=now(), deletion_receipt_id=$2
            WHERE artifact_id=$1 AND company_id=$3 AND deleted_at IS NULL
         RETURNING artifact_id, company_id, extension_id, namespace, artifact_name,
                   extension_version, blob_artifact_id, media_type, content_digest,
                   size_bytes, metadata, created_at, deleted_at, deletion_receipt_id"#,
    )
    .bind(artifact_id)
    .bind(receipt_id)
    .bind(context.company_id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(artifact_entry(row))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artifact_names_and_digests_are_bounded_and_canonicalized() {
        assert!(validate_artifact_address("exports", "report.json").is_ok());
        assert!(validate_artifact_address("exports", "bad name").is_err());
        assert!(
            validate_artifact_address("exports", &"x".repeat(MAX_ARTIFACT_NAME_BYTES + 1)).is_err()
        );
        assert_eq!(
            normalize_digest(
                "sha256:ABCDEFabcdef0123456789012345678901234567890123456789012345678901"
            )
            .expect("valid digest"),
            "sha256:abcdefabcdef0123456789012345678901234567890123456789012345678901"
        );
        assert!(normalize_digest("sha1:abcdef").is_err());
        assert!(normalize_digest("sha256:xyz").is_err());
    }

    #[test]
    fn artifact_metadata_and_size_fail_closed() {
        assert!(validate_metadata(&json!({"source": "extension"})).is_ok());
        assert!(validate_metadata(&json!(["not-an-object"])).is_err());
        assert!(validate_artifact_size(0).is_ok());
        assert!(validate_artifact_size(MAX_ARTIFACT_SIZE_BYTES).is_ok());
        assert!(validate_artifact_size(-1).is_err());
        assert!(validate_artifact_size(MAX_ARTIFACT_SIZE_BYTES + 1).is_err());
        let oversized = json!({"x": "x".repeat(MAX_ARTIFACT_METADATA_BYTES)});
        assert!(validate_metadata(&oversized).is_err());
    }
}
