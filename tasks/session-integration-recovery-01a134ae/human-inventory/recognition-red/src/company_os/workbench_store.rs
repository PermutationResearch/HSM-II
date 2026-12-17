//! Company-scoped names and immutable versions for reusable ExecutablePlans.

use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

pub const WORKBENCH_HELPER_SCHEMA_V1: &str = "hsm.company_os.workbench_helper.v1";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, FromRow)]
#[serde(rename_all = "camelCase")]
pub struct WorkbenchHelperVersionV1 {
    pub id: Uuid,
    pub company_id: Uuid,
    pub helper_name: String,
    pub version: i64,
    pub description: String,
    pub plan_digest: String,
    pub registered_by: String,
    pub registration_event_id: Uuid,
    pub registered_at: chrono::DateTime<chrono::Utc>,
}

/// Append one named version. Repeating the current content is idempotent;
/// changing it creates a new immutable version under the same company/name.
pub async fn register_helper_version(
    pool: &PgPool,
    company_id: Uuid,
    helper_name: &str,
    description: &str,
    plan_digest: &str,
    actor: &str,
) -> Result<WorkbenchHelperVersionV1, String> {
    validate_helper_metadata(helper_name, description)?;
    validate_digest(plan_digest)?;
    validate_actor(actor)?;

    let mut tx = pool
        .begin()
        .await
        .map_err(|error| format!("workbench registration transaction: {error}"))?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 102))")
        .bind(format!("{company_id}:{helper_name}"))
        .execute(&mut *tx)
        .await
        .map_err(|error| format!("workbench registration lock: {error}"))?;

    let latest = sqlx::query_as::<_, WorkbenchHelperVersionV1>(
        "SELECT id, company_id, helper_name, version, description, plan_digest, \
                registered_by, registration_event_id, registered_at \
         FROM company_workbench_helper_versions \
         WHERE company_id=$1 AND helper_name=$2 ORDER BY version DESC LIMIT 1 FOR UPDATE",
    )
    .bind(company_id)
    .bind(helper_name)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| format!("workbench latest-version lookup: {error}"))?;
    if let Some(latest) = latest {
        if latest.plan_digest == plan_digest && latest.description == description {
            tx.commit()
                .await
                .map_err(|error| format!("workbench idempotent commit: {error}"))?;
            return Ok(latest);
        }
    }

    let plan_exists = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM company_executable_plans \
         WHERE company_id=$1 AND plan_digest=$2)",
    )
    .bind(company_id)
    .bind(plan_digest)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| format!("workbench plan lookup: {error}"))?;
    if !plan_exists {
        return Err("workbench helper plan is not registered in this company".into());
    }

    let version: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(version), 0) + 1 \
         FROM company_workbench_helper_versions \
         WHERE company_id=$1 AND helper_name=$2",
    )
    .bind(company_id)
    .bind(helper_name)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| format!("workbench version allocation: {error}"))?;

    let helper_id = Uuid::new_v4();
    let event_id: Uuid = sqlx::query_scalar(
        "INSERT INTO governance_events \
             (company_id, actor, action, subject_type, subject_id, payload, severity, origin) \
         VALUES ($1, $2, 'workbench_helper_version_registered', \
                 'workbench_helper', $3, $4, 'info', 'system') RETURNING id",
    )
    .bind(company_id)
    .bind(actor)
    .bind(helper_name)
    .bind(sqlx::types::Json(serde_json::json!({
        "schema": WORKBENCH_HELPER_SCHEMA_V1,
        "helperId": helper_id,
        "helperName": helper_name,
        "version": version,
        "description": description,
        "planDigest": plan_digest,
    })))
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| format!("workbench governance event: {error}"))?;

    let helper = sqlx::query_as::<_, WorkbenchHelperVersionV1>(
        "INSERT INTO company_workbench_helper_versions \
             (id, company_id, helper_name, version, description, plan_digest, \
              registered_by, registration_event_id) \
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8) \
         RETURNING id, company_id, helper_name, version, description, plan_digest, \
                   registered_by, registration_event_id, registered_at",
    )
    .bind(helper_id)
    .bind(company_id)
    .bind(helper_name)
    .bind(version)
    .bind(description)
    .bind(plan_digest)
    .bind(actor)
    .bind(event_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| format!("workbench helper version insert: {error}"))?;

    tx.commit()
        .await
        .map_err(|error| format!("workbench registration commit: {error}"))?;
    Ok(helper)
}

pub async fn list_helpers(
    pool: &PgPool,
    company_id: Uuid,
    limit: i64,
) -> Result<Vec<WorkbenchHelperVersionV1>, String> {
    let limit = limit.clamp(1, 100);
    sqlx::query_as::<_, WorkbenchHelperVersionV1>(
        "SELECT id, company_id, helper_name, version, description, plan_digest, \
                registered_by, registration_event_id, registered_at \
         FROM ( \
             SELECT DISTINCT ON (helper_name) id, company_id, helper_name, version, \
                    description, plan_digest, registered_by, registration_event_id, registered_at \
             FROM company_workbench_helper_versions \
             WHERE company_id=$1 ORDER BY helper_name, version DESC \
         ) latest ORDER BY helper_name LIMIT $2",
    )
    .bind(company_id)
    .bind(limit)
    .fetch_all(pool)
    .await
    .map_err(|error| format!("workbench helper list: {error}"))
}

pub async fn load_helper(
    pool: &PgPool,
    company_id: Uuid,
    helper_name: &str,
    version: Option<i64>,
) -> Result<WorkbenchHelperVersionV1, String> {
    validate_helper_name(helper_name)?;
    let helper = sqlx::query_as::<_, WorkbenchHelperVersionV1>(
        "SELECT id, company_id, helper_name, version, description, plan_digest, \
                registered_by, registration_event_id, registered_at \
         FROM company_workbench_helper_versions \
         WHERE company_id=$1 AND helper_name=$2 \
           AND ($3::BIGINT IS NULL OR version=$3) \
         ORDER BY version DESC LIMIT 1",
    )
    .bind(company_id)
    .bind(helper_name)
    .bind(version)
    .fetch_optional(pool)
    .await
    .map_err(|error| format!("workbench helper lookup: {error}"))?
    .ok_or_else(|| "workbench helper version was not found in this company".to_owned())?;
    Ok(helper)
}

pub fn validate_helper_metadata(helper_name: &str, description: &str) -> Result<(), String> {
    validate_helper_name(helper_name)?;
    validate_description(description)
}

fn validate_helper_name(value: &str) -> Result<(), String> {
    if value.is_empty()
        || value.len() > 64
        || !value.as_bytes()[0].is_ascii_lowercase()
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"_-".contains(&byte))
    {
        return Err("helper name must match [a-z][a-z0-9_-]{0,63}".into());
    }
    Ok(())
}

fn validate_description(value: &str) -> Result<(), String> {
    if value.trim().is_empty() || value.len() > 512 || value.chars().any(char::is_control) {
        return Err("helper description must be 1..512 bytes without control characters".into());
    }
    Ok(())
}

fn validate_actor(value: &str) -> Result<(), String> {
    if value.trim().is_empty() || value.len() > 256 || value.chars().any(char::is_control) {
        return Err("workbench actor must be a bounded principal".into());
    }
    Ok(())
}

fn validate_digest(value: &str) -> Result<(), String> {
    let Some(hex) = value.strip_prefix("sha256:") else {
        return Err("plan_digest must be a sha256 digest".into());
    };
    if hex.len() != 64 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("plan_digest must be a 64-character sha256 digest".into());
    }
    Ok(())
}
