//! Capability-scoped namespaced state for universal extensions.
//!
//! Extensions never receive a Postgres connection, filesystem path, or
//! ambient object-store credential. These helpers re-check the database-bound
//! token at the host boundary, then perform a tenant-scoped compare-and-swap
//! mutation with a governance receipt in the same transaction.

use chrono::{DateTime, Utc};
use hsm_api_contract::extension::{
    CapabilityToken, EffectClass, ExtensionResourceScope, canonical_input_digest,
    canonical_json_bytes,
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

pub const STATE_READ_CAPABILITY: &str = "state:read";
pub const STATE_WRITE_CAPABILITY: &str = "state:write";
pub const STATE_DELETE_CAPABILITY: &str = "state:delete";
pub const STATE_RESOURCE_TYPE: &str = "extension_state";
pub const STATE_NAMESPACE_RESOURCE_TYPE: &str = "extension_state_namespace";
pub const MAX_STATE_VALUE_BYTES: usize = 256 * 1024;
pub const MAX_STATE_NAMESPACE_BYTES: usize = 128;
pub const MAX_STATE_KEY_BYTES: usize = 256;

#[derive(Debug)]
pub enum ExtensionStateError {
    Db(sqlx::Error),
    Refused(String),
    Invalid(String),
    Conflict {
        expected_version: Option<i64>,
        actual_version: Option<i64>,
    },
}

impl std::fmt::Display for ExtensionStateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Db(error) => write!(f, "extension state database error: {error}"),
            Self::Refused(reason) => write!(f, "extension state refused: {reason}"),
            Self::Invalid(reason) => write!(f, "extension state invalid: {reason}"),
            Self::Conflict {
                expected_version,
                actual_version,
            } => write!(
                f,
                "extension state CAS conflict: expected {:?}, actual {:?}",
                expected_version, actual_version
            ),
        }
    }
}

impl std::error::Error for ExtensionStateError {}

impl From<sqlx::Error> for ExtensionStateError {
    fn from(error: sqlx::Error) -> Self {
        Self::Db(error)
    }
}

impl From<ExtensionTrustError> for ExtensionStateError {
    fn from(error: ExtensionTrustError) -> Self {
        Self::Refused(error.to_string())
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionStateEntry {
    pub company_id: Uuid,
    pub extension_id: String,
    pub namespace: String,
    pub state_key: String,
    pub extension_version: String,
    pub value: Value,
    pub value_version: i64,
    pub value_digest: String,
    pub deleted_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct ExtensionStateDbRow {
    company_id: Uuid,
    extension_id: String,
    namespace: String,
    state_key: String,
    extension_version: String,
    value: SqlxJson<Value>,
    value_version: i64,
    value_digest: String,
    deleted_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

fn state_entry(row: ExtensionStateDbRow) -> ExtensionStateEntry {
    ExtensionStateEntry {
        company_id: row.company_id,
        extension_id: row.extension_id,
        namespace: row.namespace,
        state_key: row.state_key,
        extension_version: row.extension_version,
        value: row.value.0,
        value_version: row.value_version,
        value_digest: row.value_digest,
        deleted_at: row.deleted_at,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

fn validate_segment(
    field: &'static str,
    value: &str,
    max_bytes: usize,
) -> Result<(), ExtensionStateError> {
    if value.is_empty() || value.len() > max_bytes {
        return Err(ExtensionStateError::Invalid(format!(
            "{field} must be 1..={max_bytes} bytes"
        )));
    }
    if !value.bytes().all(|byte| {
        byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b':' | b'/')
    }) {
        return Err(ExtensionStateError::Invalid(format!(
            "{field} contains unsupported characters"
        )));
    }
    Ok(())
}

fn validate_state_address(namespace: &str, state_key: &str) -> Result<(), ExtensionStateError> {
    validate_segment("namespace", namespace, MAX_STATE_NAMESPACE_BYTES)?;
    validate_segment("state key", state_key, MAX_STATE_KEY_BYTES)
}

fn validate_expected_delete_version(expected_version: i64) -> Result<(), ExtensionStateError> {
    if expected_version < 1 {
        return Err(ExtensionStateError::Invalid(
            "expected state version must be positive".into(),
        ));
    }
    Ok(())
}

fn state_resource(namespace: &str, state_key: &str) -> ExtensionResourceScope {
    ExtensionResourceScope::Exact {
        resource_type: STATE_RESOURCE_TYPE.into(),
        resource_id: format!("{namespace}/{state_key}"),
    }
}

fn state_namespace_resource(namespace: &str) -> ExtensionResourceScope {
    ExtensionResourceScope::Exact {
        resource_type: STATE_NAMESPACE_RESOURCE_TYPE.into(),
        resource_id: namespace.into(),
    }
}

fn require_token_resource(
    token: &CapabilityToken,
    required_capability: &str,
    effect: EffectClass,
    resource: &ExtensionResourceScope,
) -> Result<(), ExtensionStateError> {
    if token.authorizes(required_capability, effect, resource) {
        Ok(())
    } else {
        Err(ExtensionStateError::Refused(format!(
            "capability token does not grant `{required_capability}` for the requested resource"
        )))
    }
}

async fn authorize_state(
    pool: &PgPool,
    context: CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    required_capability: &str,
    effect: EffectClass,
    resource: &ExtensionResourceScope,
) -> Result<(), ExtensionStateError> {
    require_token_resource(token, required_capability, effect, resource)?;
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
        return Err(ExtensionStateError::Refused(
            "capability token extension identity does not match state row".into(),
        ));
    }
    Ok(())
}

async fn authorize_state_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    context: CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    required_capability: &str,
    effect: EffectClass,
    resource: &ExtensionResourceScope,
) -> Result<(), ExtensionStateError> {
    verify_capability_token_tx(tx, extension_row_id, context, token, Utc::now()).await?;
    require_token_resource(token, required_capability, effect, resource)?;
    Ok(())
}

fn validate_state_value(value: &Value) -> Result<String, ExtensionStateError> {
    let bytes = canonical_json_bytes(value);
    if bytes.len() > MAX_STATE_VALUE_BYTES {
        return Err(ExtensionStateError::Invalid(format!(
            "state value exceeds {MAX_STATE_VALUE_BYTES} canonical bytes"
        )));
    }
    Ok(canonical_input_digest(value))
}

async fn append_state_receipt(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    action: &str,
    namespace: &str,
    state_key: &str,
    expected_version: Option<i64>,
    new_version: i64,
    value_digest: &str,
) -> Result<(), ExtensionStateError> {
    sqlx::query(
        r#"INSERT INTO governance_events
               (company_id, actor, action, subject_type, subject_id, payload)
           VALUES ($1, 'extension_host', $2, 'company_extension', $3, $4)"#,
    )
    .bind(company_id)
    .bind(action)
    .bind(extension_row_id.to_string())
    .bind(json!({
        "schema": "hsm.company_os.extension_state_receipt.v1",
        "token_id": token.token_id,
        "extension_id": token.extension_id,
        "extension_version": token.extension_version,
        "namespace": namespace,
        "state_key": state_key,
        "expected_version": expected_version,
        "new_version": new_version,
        "value_digest": value_digest,
        "value_excluded": true,
    }))
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Read one live state value. Deleted rows remain as tombstones for CAS
/// version continuity and are returned as `None`.
pub async fn get_state(
    pool: &PgPool,
    context: CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    namespace: &str,
    state_key: &str,
) -> Result<Option<ExtensionStateEntry>, ExtensionStateError> {
    validate_state_address(namespace, state_key)?;
    let resource = state_resource(namespace, state_key);
    authorize_state(
        pool,
        context,
        extension_row_id,
        token,
        STATE_READ_CAPABILITY,
        EffectClass::ReadOnly,
        &resource,
    )
    .await?;
    let row = sqlx::query_as::<_, ExtensionStateDbRow>(
        r#"SELECT company_id, extension_id, namespace, state_key,
                  extension_version, value, value_version, value_digest,
                  deleted_at, created_at, updated_at
             FROM company_extension_state
            WHERE company_id = $1
              AND extension_id = $2
              AND namespace = $3
              AND state_key = $4
              AND deleted_at IS NULL"#,
    )
    .bind(context.company_id)
    .bind(&token.extension_id)
    .bind(namespace)
    .bind(state_key)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(state_entry))
}

/// List one namespace for migration/export tooling. The read remains bounded
/// and token-scoped; callers cannot enumerate another extension's namespace.
pub async fn list_state(
    pool: &PgPool,
    context: CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    namespace: &str,
    limit: i64,
) -> Result<Vec<ExtensionStateEntry>, ExtensionStateError> {
    validate_segment("namespace", namespace, MAX_STATE_NAMESPACE_BYTES)?;
    let resource = state_namespace_resource(namespace);
    authorize_state(
        pool,
        context,
        extension_row_id,
        token,
        STATE_READ_CAPABILITY,
        EffectClass::ReadOnly,
        &resource,
    )
    .await?;
    let limit = limit.clamp(1, 500);
    let rows = sqlx::query_as::<_, ExtensionStateDbRow>(
        r#"SELECT company_id, extension_id, namespace, state_key,
                  extension_version, value, value_version, value_digest,
                  deleted_at, created_at, updated_at
             FROM company_extension_state
            WHERE company_id = $1
              AND extension_id = $2
              AND namespace = $3
              AND deleted_at IS NULL
            ORDER BY state_key
            LIMIT $4"#,
    )
    .bind(context.company_id)
    .bind(&token.extension_id)
    .bind(namespace)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(state_entry).collect())
}

/// Create or update one state value with a compare-and-swap precondition.
/// `None` means create-only; `Some(version)` requires that exact current
/// version. There is intentionally no unconditional overwrite operation.
pub async fn put_state_cas(
    pool: &PgPool,
    context: CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    namespace: &str,
    state_key: &str,
    expected_version: Option<i64>,
    value: Value,
) -> Result<ExtensionStateEntry, ExtensionStateError> {
    validate_state_address(namespace, state_key)?;
    let value_digest = validate_state_value(&value)?;
    let resource = state_resource(namespace, state_key);
    authorize_state(
        pool,
        context,
        extension_row_id,
        token,
        STATE_WRITE_CAPABILITY,
        EffectClass::DatabaseMutation,
        &resource,
    )
    .await?;

    let mut tx = pool.begin().await?;
    authorize_state_tx(
        &mut tx,
        context,
        extension_row_id,
        token,
        STATE_WRITE_CAPABILITY,
        EffectClass::DatabaseMutation,
        &resource,
    )
    .await?;
    let current = sqlx::query_as::<_, ExtensionStateDbRow>(
        r#"SELECT company_id, extension_id, namespace, state_key,
                  extension_version, value, value_version, value_digest,
                  deleted_at, created_at, updated_at
             FROM company_extension_state
            WHERE company_id = $1
              AND extension_id = $2
              AND namespace = $3
              AND state_key = $4
            FOR UPDATE"#,
    )
    .bind(context.company_id)
    .bind(&token.extension_id)
    .bind(namespace)
    .bind(state_key)
    .fetch_optional(&mut *tx)
    .await?;

    let (new_version, entry) = match current {
        None => {
            if expected_version.is_some() {
                return Err(ExtensionStateError::Conflict {
                    expected_version,
                    actual_version: None,
                });
            }
            let new_version = 1;
            append_state_receipt(
                &mut tx,
                context.company_id,
                extension_row_id,
                token,
                "authored_extension_state_created",
                namespace,
                state_key,
                expected_version,
                new_version,
                &value_digest,
            )
            .await?;
            let row = sqlx::query_as::<_, ExtensionStateDbRow>(
                r#"INSERT INTO company_extension_state
                   (company_id, extension_id, namespace, state_key,
                    extension_row_id, extension_version, value, value_version,
                    value_digest)
                   VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)
                   RETURNING company_id, extension_id, namespace, state_key,
                             extension_version, value, value_version,
                             value_digest, deleted_at, created_at, updated_at"#,
            )
            .bind(context.company_id)
            .bind(&token.extension_id)
            .bind(namespace)
            .bind(state_key)
            .bind(extension_row_id)
            .bind(&token.extension_version)
            .bind(SqlxJson(value))
            .bind(new_version)
            .bind(&value_digest)
            .fetch_one(&mut *tx)
            .await?;
            (new_version, state_entry(row))
        }
        Some(current) => {
            if expected_version != Some(current.value_version) {
                return Err(ExtensionStateError::Conflict {
                    expected_version,
                    actual_version: Some(current.value_version),
                });
            }
            let new_version = current
                .value_version
                .checked_add(1)
                .ok_or_else(|| ExtensionStateError::Invalid("state version overflow".into()))?;
            append_state_receipt(
                &mut tx,
                context.company_id,
                extension_row_id,
                token,
                "authored_extension_state_updated",
                namespace,
                state_key,
                expected_version,
                new_version,
                &value_digest,
            )
            .await?;
            let row = sqlx::query_as::<_, ExtensionStateDbRow>(
                r#"UPDATE company_extension_state
                      SET extension_row_id = $5,
                          extension_version = $6,
                          value = $7,
                          value_version = $8,
                          value_digest = $9,
                          deleted_at = NULL,
                          updated_at = now()
                    WHERE company_id = $1
                      AND extension_id = $2
                      AND namespace = $3
                      AND state_key = $4
                      AND value_version = $10
                   RETURNING company_id, extension_id, namespace, state_key,
                             extension_version, value, value_version,
                             value_digest, deleted_at, created_at, updated_at"#,
            )
            .bind(context.company_id)
            .bind(&token.extension_id)
            .bind(namespace)
            .bind(state_key)
            .bind(extension_row_id)
            .bind(&token.extension_version)
            .bind(SqlxJson(value))
            .bind(new_version)
            .bind(&value_digest)
            .bind(current.value_version)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| ExtensionStateError::Conflict {
                expected_version,
                actual_version: Some(current.value_version),
            })?;
            (new_version, state_entry(row))
        }
    };
    debug_assert_eq!(entry.value_version, new_version);
    tx.commit().await?;
    Ok(entry)
}

/// Tombstone one state value while preserving its CAS version history.
pub async fn delete_state_cas(
    pool: &PgPool,
    context: CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    namespace: &str,
    state_key: &str,
    expected_version: i64,
) -> Result<ExtensionStateEntry, ExtensionStateError> {
    validate_state_address(namespace, state_key)?;
    validate_expected_delete_version(expected_version)?;
    let resource = state_resource(namespace, state_key);
    authorize_state(
        pool,
        context,
        extension_row_id,
        token,
        STATE_DELETE_CAPABILITY,
        EffectClass::DatabaseMutation,
        &resource,
    )
    .await?;
    let tombstone_digest = canonical_input_digest(&Value::Null);
    let mut tx = pool.begin().await?;
    authorize_state_tx(
        &mut tx,
        context,
        extension_row_id,
        token,
        STATE_DELETE_CAPABILITY,
        EffectClass::DatabaseMutation,
        &resource,
    )
    .await?;
    let new_version = expected_version
        .checked_add(1)
        .ok_or_else(|| ExtensionStateError::Invalid("state version overflow".into()))?;
    append_state_receipt(
        &mut tx,
        context.company_id,
        extension_row_id,
        token,
        "authored_extension_state_deleted",
        namespace,
        state_key,
        Some(expected_version),
        new_version,
        &tombstone_digest,
    )
    .await?;
    let row = sqlx::query_as::<_, ExtensionStateDbRow>(
        r#"UPDATE company_extension_state
              SET value = 'null'::jsonb,
                  value_version = $5,
                  value_digest = $6,
                  deleted_at = now(),
                  updated_at = now()
            WHERE company_id = $1
              AND extension_id = $2
              AND namespace = $3
              AND state_key = $4
              AND value_version = $7
              AND deleted_at IS NULL
         RETURNING company_id, extension_id, namespace, state_key,
                   extension_version, value, value_version, value_digest,
                   deleted_at, created_at, updated_at"#,
    )
    .bind(context.company_id)
    .bind(&token.extension_id)
    .bind(namespace)
    .bind(state_key)
    .bind(new_version)
    .bind(&tombstone_digest)
    .bind(expected_version)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ExtensionStateError::Conflict {
        expected_version: Some(expected_version),
        actual_version: None,
    })?;
    tx.commit().await?;
    Ok(state_entry(row))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn state_addresses_accept_only_bounded_namespaced_segments() {
        assert!(validate_state_address("settings", "theme.dark").is_ok());
        assert!(validate_state_address("tenant/a", "key:v1").is_ok());
        assert!(validate_state_address("", "key").is_err());
        assert!(validate_state_address("namespace", "").is_err());
        assert!(validate_state_address("namespace with spaces", "key").is_err());
        assert!(validate_state_address("namespace", "key\\n").is_err());
        assert!(validate_state_address("namespace", "emoji-🙂").is_err());
        assert!(validate_state_address("namespace", &"n".repeat(MAX_STATE_KEY_BYTES + 1)).is_err());
    }

    #[test]
    fn state_values_are_digest_bound_and_size_bounded() {
        let first = json!({"b": 2, "a": 1});
        let second = json!({"a": 1, "b": 2});
        let first_digest = validate_state_value(&first).expect("first value is valid");
        let second_digest = validate_state_value(&second).expect("second value is valid");
        assert_eq!(first_digest, second_digest);
        assert_eq!(first_digest, canonical_input_digest(&first));

        let oversized = Value::String("x".repeat(MAX_STATE_VALUE_BYTES));
        assert!(matches!(
            validate_state_value(&oversized),
            Err(ExtensionStateError::Invalid(reason)) if reason.contains("exceeds")
        ));
    }

    #[test]
    fn state_capabilities_fail_closed() {
        let token = CapabilityToken {
            schema: "hsm.extension.capability_token.v1".into(),
            token_id: Uuid::new_v4().to_string(),
            company_id: Uuid::new_v4(),
            principal_id: Uuid::new_v4(),
            task_id: None,
            run_id: None,
            extension_id: "example.extension".into(),
            extension_version: "1.0.0".into(),
            grants: vec![hsm_api_contract::extension::CapabilityGrant {
                capability: STATE_READ_CAPABILITY.into(),
                effect: EffectClass::ReadOnly,
                resources: vec![state_resource("prefs", "theme")],
            }],
            audience: "company-os".into(),
            issued_at: Utc::now(),
            expires_at: Utc::now() + chrono::Duration::minutes(5),
            generation_epoch: 1,
            delegable: false,
        };
        let resource = state_resource("prefs", "theme");
        assert!(
            require_token_resource(
                &token,
                STATE_READ_CAPABILITY,
                EffectClass::ReadOnly,
                &resource
            )
            .is_ok()
        );
        assert!(matches!(
            require_token_resource(
                &token,
                STATE_WRITE_CAPABILITY,
                EffectClass::DatabaseMutation,
                &resource
            ),
            Err(ExtensionStateError::Refused(reason)) if reason.contains("state:write")
        ));
    }

    #[test]
    fn deletion_requires_a_positive_cas_version() {
        assert!(validate_expected_delete_version(1).is_ok());
        assert!(matches!(
            validate_expected_delete_version(0),
            Err(ExtensionStateError::Invalid(reason)) if reason.contains("positive")
        ));
        assert!(matches!(
            validate_expected_delete_version(-1),
            Err(ExtensionStateError::Invalid(reason)) if reason.contains("positive")
        ));
    }
}
