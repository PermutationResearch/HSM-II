//! Governed product surfaces for the Company OS Extension Center.
//!
//! The trust registry and rollout ledger remain the authorities.  This module
//! only composes those authorities into desktop-facing admission, inspection,
//! store, broker, runtime-safety, and read-only debugging surfaces.  In
//! particular, it never accepts a local manifest as trusted and never returns
//! a credential, object-store key, or native library path.

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use hsm_api_contract::extension::ExtensionManifest;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::{PgPool, Postgres, Transaction};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path as FsPath,
};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{db_err, no_db, verify_company};

pub const ADMISSION_SCHEMA: &str = "hsm.company_os.extension_admission.v1";
pub const INSPECTION_SCHEMA: &str = "hsm.company_os.extension_inspection.v1";
pub const STORE_SCHEMA: &str = "hsm.company_os.extension_store.v1";
pub const DOCTOR_SCHEMA: &str = "hsm.company_os.extension_doctor.v1";
pub const DEBUG_SCHEMA: &str = "hsm.company_os.extension_debug.v1";
pub const RUNTIME_SCHEMA: &str = "hsm.company_os.extension_runtime.v1";
pub const MCP_SCHEMA: &str = "hsm.company_os.extension_mcp_declaration.v1";
pub const BROKER_SCHEMA: &str = "hsm.company_os.extension_broker_contribution.v1";
pub const DEV_LINK_SCHEMA: &str = "hsm.company_os.extension_dev_link.v1";
pub const CRASH_LOOP_THRESHOLD: i32 = 3;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AdmissionRequest {
    manifest: Value,
    artifact_id: Uuid,
    artifact_digest: String,
    artifact_size_bytes: i64,
    artifact_media_type: String,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    expected_current_version: Option<String>,
    #[serde(default)]
    public_listing: bool,
}

#[derive(Debug, Deserialize)]
struct VersionQuery {
    #[serde(default)]
    version: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct McpDeclarationRequest {
    version: String,
    name: String,
    transport: String,
    #[serde(default)]
    endpoint: Option<String>,
    #[serde(default)]
    command: Option<String>,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env_refs: Vec<String>,
    #[serde(default)]
    requested_capabilities: Vec<String>,
    #[serde(default)]
    expected_generation_epoch: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BrokerContributionRequest {
    version: String,
    kind: String,
    contract_schema: String,
    #[serde(default)]
    capabilities: Vec<String>,
    #[serde(default)]
    expected_generation_epoch: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DevLinkRequest {
    version: String,
    source_path: String,
    source_digest: String,
    #[serde(default)]
    hot_reload: bool,
    #[serde(default)]
    expected_generation_epoch: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SafeModeRequest {
    enabled: bool,
    #[serde(default)]
    reason: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CrashReportRequest {
    version: String,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    expected_generation_epoch: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct StoreQuery {
    #[serde(default)]
    q: Option<String>,
    #[serde(default)]
    capability: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct TrustedSignerConfig {
    signer: String,
    #[serde(rename = "publicKey", alias = "public_key")]
    public_key: String,
}

fn error(status: StatusCode, message: impl Into<String>) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "error": message.into() })))
}

fn invalid(message: impl Into<String>) -> (StatusCode, Json<Value>) {
    error(StatusCode::BAD_REQUEST, message)
}

fn conflict(message: impl Into<String>) -> (StatusCode, Json<Value>) {
    error(StatusCode::CONFLICT, message)
}

fn admission_error(
    error_value: super::extension_trust::ExtensionTrustError,
) -> (StatusCode, Json<Value>) {
    use super::extension_trust::ExtensionTrustError;
    match error_value {
        ExtensionTrustError::ManifestRejected(reason) => {
            error(StatusCode::UNPROCESSABLE_ENTITY, reason)
        }
        ExtensionTrustError::InvalidTransition { .. }
        | ExtensionTrustError::StaleGeneration { .. } => conflict(error_value.to_string()),
        ExtensionTrustError::InvocationRefused(reason) => error(StatusCode::FORBIDDEN, reason),
        ExtensionTrustError::Db(db) => db_err("extension_center.admission", db),
    }
}

fn validate_sha256(value: &str, field: &str) -> Result<String, (StatusCode, Json<Value>)> {
    let Some(hex) = value.strip_prefix("sha256:") else {
        return Err(invalid(format!("{field} must use sha256:<64 hex>")));
    };
    if hex.len() != 64 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(invalid(format!("{field} must use sha256:<64 hex>")));
    }
    Ok(format!("sha256:{}", hex.to_ascii_lowercase()))
}

/// The trust signature covers the canonical manifest, not the package bytes.
/// Admission is only bound to the code that will run when the signed manifest
/// names the exact package digest being admitted.
fn require_signed_package_binding(
    manifest: &Value,
    artifact_digest: &str,
) -> Result<(), (StatusCode, Json<Value>)> {
    let Some(declared) = manifest
        .pointer("/metadata/digest")
        .and_then(Value::as_str)
    else {
        return Err(invalid(
            "signed manifest must declare metadata.digest for the package it signs",
        ));
    };
    if validate_sha256(declared, "metadata.digest")? != artifact_digest {
        return Err(conflict(
            "artifact digest does not match the signed manifest metadata.digest",
        ));
    }
    Ok(())
}

fn validate_text(field: &str, value: &str, max: usize) -> Result<(), (StatusCode, Json<Value>)> {
    if value.trim().is_empty()
        || value.len() > max
        || value.bytes().any(|byte| byte.is_ascii_control())
    {
        return Err(invalid(format!(
            "{field} must be a bounded non-control string"
        )));
    }
    Ok(())
}

fn load_trusted_signers() -> Result<Vec<(String, String)>, (StatusCode, Json<Value>)> {
    let Some(raw) = std::env::var_os("HSM_COMPANY_EXTENSION_TRUSTED_SIGNERS") else {
        return Err(error(
            StatusCode::SERVICE_UNAVAILABLE,
            "signed extension admission is not configured (set HSM_COMPANY_EXTENSION_TRUSTED_SIGNERS)",
        ));
    };
    let signers: Vec<TrustedSignerConfig> = serde_json::from_str(&raw.to_string_lossy())
        .map_err(|_| invalid("HSM_COMPANY_EXTENSION_TRUSTED_SIGNERS must be a JSON array"))?;
    if signers.is_empty() {
        return Err(error(
            StatusCode::SERVICE_UNAVAILABLE,
            "no trusted extension signers are configured",
        ));
    }
    if signers
        .iter()
        .any(|signer| signer.signer.trim().is_empty() || signer.public_key.trim().is_empty())
    {
        return Err(invalid(
            "trusted signer entries require signer and publicKey",
        ));
    }
    Ok(signers
        .into_iter()
        .map(|signer| (signer.signer, signer.public_key))
        .collect())
}

async fn authorize_read(
    pool: &PgPool,
    company_id: Uuid,
    headers: &HeaderMap,
) -> Result<(), (StatusCode, Json<Value>)> {
    super::extension_registry::authorize_registry_read(pool, company_id, headers).await
}

async fn verify_blob_pointer_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    request: &AdmissionRequest,
    digest: &str,
) -> Result<(), (StatusCode, Json<Value>)> {
    let row: Option<(i32, Option<String>, SqlxJson<Value>)> = sqlx::query_as(
        "SELECT byte_size, content_type, metadata FROM company_blob_artifacts WHERE id=$1 AND company_id=$2",
    )
    .bind(request.artifact_id)
    .bind(company_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|e| db_err("extension_center.blob_lookup", e))?;
    let Some((size, content_type, metadata)) = row else {
        return Err(error(
            StatusCode::NOT_FOUND,
            "artifact pointer is not in this company",
        ));
    };
    if i64::from(size) != request.artifact_size_bytes {
        return Err(conflict(
            "artifact size does not match the immutable blob index",
        ));
    }
    if content_type.as_deref() != Some(request.artifact_media_type.trim()) {
        return Err(conflict(
            "artifact media type does not match the immutable blob index",
        ));
    }
    let indexed_digest = metadata
        .0
        .get("content_digest")
        .and_then(Value::as_str)
        .or_else(|| metadata.0.get("contentDigest").and_then(Value::as_str));
    if indexed_digest != Some(digest) {
        return Err(conflict(
            "artifact digest does not match the immutable blob index",
        ));
    }
    Ok(())
}

fn manifest_identity(manifest: &Value) -> Result<(String, String), (StatusCode, Json<Value>)> {
    let universal: ExtensionManifest = serde_json::from_value(manifest.clone()).map_err(|e| {
        invalid(format!(
            "manifest does not match the universal extension contract: {e}"
        ))
    })?;
    universal
        .validate()
        .map_err(|e| invalid(format!("manifest contract rejected: {e}")))?;
    Ok((universal.metadata.id, universal.metadata.version))
}

struct ValidatedAdmission {
    digest: String,
    extension_id: String,
    version: String,
}

/// Request-only admission checks, run before any database work. Admission is
/// signed-only, so the manifest must name the exact package being admitted;
/// the blob index check later ties that digest to tenant-owned bytes.
fn validate_admission_request(
    request: &AdmissionRequest,
) -> Result<ValidatedAdmission, (StatusCode, Json<Value>)> {
    let digest = validate_sha256(&request.artifact_digest, "artifactDigest")?;
    if request.artifact_size_bytes <= 0 || request.artifact_media_type.trim().is_empty() {
        return Err(invalid(
            "artifactSizeBytes must be positive and artifactMediaType is required",
        ));
    }
    let (extension_id, version) = manifest_identity(&request.manifest)?;
    super::extension_trust::verify_signed_package_binding(&request.manifest, &digest).map_err(
        |refusal| {
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(json!({ "error": refusal.detail, "reason_code": refusal.reason_code })),
            )
        },
    )?;
    Ok(ValidatedAdmission {
        digest,
        extension_id,
        version,
    })
}

fn redact_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    matches!(
        key.as_str(),
        "signature"
            | "token"
            | "access_token"
            | "accesstoken"
            | "bearer"
            | "authorization"
            | "password"
            | "private_key"
            | "privatekey"
            | "secret"
            | "secret_value"
            | "secretvalue"
            | "client_secret"
            | "clientsecret"
            | "api_key"
            | "apikey"
            | "fil_one_key"
            | "filonekey"
            | "fil_one_bucket"
            | "filonebucket"
            | "object_key"
            | "objectkey"
            | "source_path"
            | "sourcepath"
    ) || key.contains("credential")
}

/// Preserve the declarative manifest shape while removing credentials and
/// detached signature material. Permission names remain inspectable.
fn safe_manifest(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = Map::new();
            for (key, value) in map {
                if redact_key(key) {
                    continue;
                }
                out.insert(key.clone(), safe_manifest(value));
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(safe_manifest).collect()),
        other => other.clone(),
    }
}

fn permission_names(manifest: &Value) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    if let Some(capabilities) = manifest
        .pointer("/spec/capabilities")
        .and_then(Value::as_array)
    {
        for capability in capabilities {
            if let Some(id) = capability.get("id").and_then(Value::as_str) {
                names.insert(id.to_owned());
            }
        }
    }
    for pointer in [
        "/spec/permissions/network",
        "/spec/permissions/secrets",
        "/spec/permissions/companyScopes",
        "/spec/permissions/filesystem",
        "/spec/permissions/processes",
    ] {
        if let Some(values) = manifest.pointer(pointer).and_then(Value::as_array) {
            for value in values.iter().filter_map(Value::as_str) {
                names.insert(value.to_owned());
            }
        }
    }
    names
}

fn string_set(value: &Value) -> BTreeSet<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

async fn registry_row(
    pool: &PgPool,
    company_id: Uuid,
    extension_id: &str,
    version: Option<&str>,
) -> Result<Option<super::extension_trust::ExtensionRegistryEntry>, (StatusCode, Json<Value>)> {
    super::extension_trust::get_registry_entry(pool, company_id, extension_id, version)
        .await
        .map_err(|e| db_err("extension_center.registry", e))
}

pub(crate) fn dependency_version_satisfies(candidate: &str, constraint: Option<&str>) -> bool {
    let Some(constraint) = constraint.map(str::trim).filter(|value| !value.is_empty()) else {
        return true;
    };
    if matches!(constraint, "*" | "latest") {
        return true;
    }
    let exact = constraint.strip_prefix('=').unwrap_or(constraint);
    if let Some(prefix) = exact.strip_suffix(".*") {
        return candidate == prefix || candidate.starts_with(&format!("{prefix}."));
    }
    if let Some(prefix) = exact.strip_prefix('^') {
        let parse = |version: &str, allow_partial: bool| -> Option<(u64, u64, u64, usize)> {
            let parts: Vec<_> = version.split('.').collect();
            if parts.is_empty() || parts.len() > 3 || (!allow_partial && parts.len() != 3) {
                return None;
            }
            let mut numbers = [0_u64; 3];
            for (index, part) in parts.iter().enumerate() {
                numbers[index] = part.parse().ok()?;
            }
            Some((numbers[0], numbers[1], numbers[2], parts.len()))
        };
        let Some((major, minor, patch, precision)) = parse(prefix, true) else {
            return false;
        };
        let Some((candidate_major, candidate_minor, candidate_patch, _)) = parse(candidate, false)
        else {
            return false;
        };
        let candidate = (candidate_major, candidate_minor, candidate_patch);
        let lower = (major, minor, patch);
        let upper = if major > 0 {
            (major.saturating_add(1), 0, 0)
        } else if precision == 1 {
            (1, 0, 0)
        } else if minor > 0 || precision == 2 {
            (0, minor.saturating_add(1), 0)
        } else {
            (0, 0, patch.saturating_add(1))
        };
        return candidate >= lower && candidate < upper;
    }
    candidate == exact
}

/// Resolve declarative dependencies against currently reviewable/trusted
/// registry rows.  This is an inspection/read surface; lifecycle admission
/// still re-checks trust and generation under its mutation transaction.
async fn dependency_check(
    pool: &PgPool,
    company_id: Uuid,
    manifest: &Value,
) -> Result<Value, (StatusCode, Json<Value>)> {
    let parsed: ExtensionManifest = if manifest.get("apiVersion").is_none() {
        return Ok(json!({
            "available": true,
            "dependencies": [],
            "reason": "legacy_manifest_has_no_dependency_declarations",
        }));
    } else {
        serde_json::from_value(manifest.clone()).map_err(|decode_error| {
            error(
                StatusCode::UNPROCESSABLE_ENTITY,
                format!("manifest dependency contract is invalid: {decode_error}"),
            )
        })?
    };
    let available: Vec<(String, String)> = sqlx::query_as(
        "SELECT extension_id, version FROM company_extensions WHERE company_id=$1 AND status IN ('reviewed','trusted')",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("extension_center.dependencies", e))?;
    let mut versions = BTreeMap::<String, Vec<String>>::new();
    for (id, version) in available {
        versions
            .entry(id.to_ascii_lowercase())
            .or_default()
            .push(version);
    }
    let dependencies = parsed
        .spec
        .dependencies
        .iter()
        .map(|dependency| {
            let candidates = versions
                .get(&dependency.id.to_ascii_lowercase())
                .cloned()
                .unwrap_or_default();
            let satisfied = candidates.iter().any(|version| {
                dependency_version_satisfies(version, dependency.version_constraint.as_deref())
            });
            json!({
                "id": dependency.id,
                "versionConstraint": dependency.version_constraint,
                "availableVersions": candidates,
                "satisfied": satisfied,
                "requiredStatus": ["reviewed", "trusted"],
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({
        "available": dependencies.iter().all(|value| value["satisfied"] == true),
        "matcher": "exact|prefix|caret|wildcard",
        "dependencies": dependencies,
    }))
}

async fn extension_row_id(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    extension_id: &str,
    version: &str,
    expected_epoch: Option<i64>,
) -> Result<(Uuid, String, i64), (StatusCode, Json<Value>)> {
    let row: Option<(Uuid, String, i64)> = sqlx::query_as(
        "SELECT id, status, generation_epoch FROM company_extensions WHERE company_id=$1 AND extension_id=$2 AND version=$3 FOR UPDATE",
    )
    .bind(company_id)
    .bind(extension_id)
    .bind(version)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|e| db_err("extension_center.extension_lookup", e))?;
    let Some((id, status, epoch)) = row else {
        return Err(error(StatusCode::NOT_FOUND, "extension version not found"));
    };
    if let Some(expected) = expected_epoch {
        if expected != epoch {
            return Err(conflict(format!(
                "stale generation epoch: expected {expected}, actual {epoch}"
            )));
        }
    }
    Ok((id, status, epoch))
}

fn safe_path(value: &str) -> Result<(), (StatusCode, Json<Value>)> {
    validate_text("sourcePath", value, 2_048)?;
    let path = FsPath::new(value);
    if path
        .components()
        .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return Err(invalid(
            "sourcePath may not contain parent-directory traversal",
        ));
    }
    if !path.is_absolute() {
        return Err(invalid("sourcePath must be an absolute development path"));
    }
    Ok(())
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/extensions/admissions",
            post(admit_extension),
        )
        .route(
            "/api/company/companies/:company_id/extensions/store",
            get(list_store),
        )
        .route(
            "/api/company/companies/:company_id/extensions/inspection/:extension_id",
            get(inspect_extension),
        )
        .route(
            "/api/company/companies/:company_id/extensions/:extension_id/inspection",
            get(inspect_extension),
        )
        .route(
            "/api/company/companies/:company_id/extensions/doctor",
            get(extension_doctor),
        )
        .route(
            "/api/company/companies/:company_id/extensions/runtime",
            get(extension_runtime),
        )
        .route(
            "/api/company/companies/:company_id/extensions/runtime/safe-mode",
            post(set_safe_mode),
        )
        .route(
            "/api/company/companies/:company_id/extensions/:extension_id/debug",
            get(debug_extension),
        )
        .route(
            "/api/company/companies/:company_id/extensions/:extension_id/mcp-declarations",
            get(list_mcp_declarations).post(declare_mcp),
        )
        .route(
            "/api/company/companies/:company_id/extensions/:extension_id/contributions",
            post(declare_broker_contribution),
        )
        .route(
            "/api/company/companies/:company_id/extensions/:extension_id/dev-links",
            post(link_dev_extension),
        )
        .route(
            "/api/company/companies/:company_id/extensions/:extension_id/health/crash",
            post(record_crash),
        )
}

async fn admit_extension(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(request): Json<AdmissionRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let digest = validate_sha256(&request.artifact_digest, "artifactDigest")?;
    if request.artifact_size_bytes <= 0 || request.artifact_media_type.trim().is_empty() {
        return Err(invalid(
            "artifactSizeBytes must be positive and artifactMediaType is required",
        ));
    }
    let (extension_id, version) = manifest_identity(&request.manifest)?;
    require_signed_package_binding(&request.manifest, &digest)?;
    let mode = request.mode.as_deref().unwrap_or("stage");
    if !matches!(mode, "stage" | "update") {
        return Err(invalid("mode must be stage or update"));
    }
    let signers = load_trusted_signers()?;
    let signer_refs = signers
        .iter()
        .map(
            |(signer, public_key)| super::extension_trust::TrustedSigner {
                signer: signer.as_str(),
                public_key_base64: public_key.as_str(),
            },
        )
        .collect::<Vec<_>>();
    let expected_hash = super::extension_trust::canonical_manifest_hash(&request.manifest);

    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("extension_center.admission.begin", e))?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, "company_os:extensions")
        .await?;
    let (actor, governance) = super::tool_catalog::require_governed_principal_tx(
        &mut tx,
        company_id,
        &headers,
        "company_os:extensions",
    )
    .await?;
    verify_blob_pointer_tx(&mut tx, company_id, &request, &digest).await?;
    let already_admitted: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_extensions WHERE company_id=$1 AND extension_id=$2 AND version=$3)",
    )
    .bind(company_id)
    .bind(&extension_id)
    .bind(&version)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("extension_center.admission.identity", e))?;
    if already_admitted {
        return Err(conflict(
            "this extension version has already been admitted; publish a new immutable version",
        ));
    }
    if mode == "update" {
        let current: Option<(String, String)> = sqlx::query_as(
            "SELECT version, status FROM company_extensions
             WHERE company_id=$1 AND extension_id=$2
             ORDER BY created_at DESC, id DESC LIMIT 1 FOR UPDATE",
        )
        .bind(company_id)
        .bind(&extension_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| db_err("extension_center.admission.current_version", e))?;
        let Some((current_version, _current_status)) = current else {
            return Err(error(
                StatusCode::NOT_FOUND,
                "cannot update an extension that is not installed",
            ));
        };
        if request.expected_current_version.as_deref() != Some(current_version.as_str()) {
            return Err(conflict(
                "update requires the current registry version as expectedCurrentVersion",
            ));
        }
        if current_version == version {
            return Err(conflict("update must publish a new extension version"));
        }
    }
    let row = super::extension_trust::register_extension_tx(
        &mut tx,
        company_id,
        &request.manifest,
        &expected_hash,
        true,
        &signer_refs,
    )
    .await
    .map_err(admission_error)?;
    let metadata = json!({
        "schema": ADMISSION_SCHEMA,
        "signed": true,
        "publicListing": request.public_listing,
        "manifestHash": expected_hash,
        "artifactDigest": digest,
    });
    let artifact_name = format!("package-{version}");
    let artifact_id: Option<Uuid> = sqlx::query_scalar(
        r#"INSERT INTO company_extension_artifacts
             (company_id, extension_id, namespace, artifact_name, extension_row_id,
              extension_version, blob_artifact_id, media_type, content_digest,
              size_bytes, metadata)
           VALUES ($1,$2,'package',$3,$4,$5,$6,$7,$8,$9,$10)
           ON CONFLICT (company_id, extension_id, namespace, content_digest)
             WHERE deleted_at IS NULL DO NOTHING
           RETURNING artifact_id"#,
    )
    .bind(company_id)
    .bind(&extension_id)
    .bind(artifact_name)
    .bind(row.id)
    .bind(&version)
    .bind(request.artifact_id)
    .bind(&request.artifact_media_type)
    .bind(&digest)
    .bind(request.artifact_size_bytes)
    .bind(SqlxJson(metadata.clone()))
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| db_err("extension_center.admission.artifact", e))?;
    let artifact_id = if let Some(artifact_id) = artifact_id {
        super::tool_catalog::record_governed_receipt_tx(
            &mut tx,
            company_id,
            &actor,
            "extension_artifact_admitted",
            "company_extension_artifact",
            &artifact_id.to_string(),
            metadata.clone(),
            &governance,
        )
        .await?;
        artifact_id
    } else {
        sqlx::query_scalar(
            "SELECT artifact_id FROM company_extension_artifacts WHERE company_id=$1 AND extension_id=$2 AND namespace='package' AND content_digest=$3 AND deleted_at IS NULL",
        )
        .bind(company_id)
        .bind(&extension_id)
        .bind(&digest)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| db_err("extension_center.admission.artifact_existing", e))?
    };
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        if mode == "update" {
            "extension_admission_updated"
        } else {
            "extension_admission_staged"
        },
        "company_extension",
        &row.id.to_string(),
        json!({
            "extensionId": extension_id,
            "version": version,
            "manifestHash": expected_hash,
            "artifactId": artifact_id,
            "artifactDigest": digest,
            "mode": mode,
            "signed": true,
        }),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("extension_center.admission.commit", e))?;

    Ok(Json(json!({
        "schema": ADMISSION_SCHEMA,
        "companyId": company_id,
        "mode": mode,
        "signed": true,
        "artifact": {
            "artifactId": artifact_id,
            "digest": digest,
            "sizeBytes": request.artifact_size_bytes,
            "mediaType": request.artifact_media_type,
        },
        "extension": {
            "id": row.id,
            "extensionId": row.extension_id,
            "version": row.version,
            "manifestHash": row.manifest_hash,
            "status": row.status,
            "generationEpoch": row.generation_epoch,
        },
    })))
}

async fn list_store(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Query(query): Query<StoreQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    authorize_read(pool, company_id, &headers).await?;
    let public_versions = sqlx::query_as::<_, (String, String)>(
        r#"SELECT DISTINCT extension_id, extension_version
             FROM company_extension_artifacts
            WHERE company_id=$1 AND namespace='package' AND deleted_at IS NULL
              AND metadata->>'publicListing'='true'"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|error| db_err("extension_center.store.public_listings", error))?
    .into_iter()
    .collect::<std::collections::BTreeSet<_>>();
    let entries = super::extension_trust::list_registry(
        pool,
        company_id,
        None,
        None,
        query.limit.unwrap_or(100),
    )
    .await
    .map_err(|e| db_err("extension_center.store", e))?;
    let q = query.q.as_deref().map(str::to_ascii_lowercase);
    let capability = query.capability.as_deref();
    let extensions = entries
        .into_iter()
        .filter(|entry| {
            public_versions.contains(&(entry.extension_id.clone(), entry.version.clone()))
        })
        .filter(|entry| matches!(entry.status.as_str(), "reviewed" | "trusted"))
        .filter(|entry| {
            q.as_deref().is_none_or(|q| {
                entry.extension_id.to_ascii_lowercase().contains(q)
                    || entry.publisher.to_ascii_lowercase().contains(q)
            })
        })
        .filter(|entry| {
            capability.is_none_or(|wanted| {
                entry
                    .requested_capabilities
                    .as_array()
                    .is_some_and(|values| values.iter().any(|value| value.as_str() == Some(wanted)))
            })
        })
        .map(|entry| {
            json!({
                "id": entry.id,
                "extensionId": entry.extension_id,
                "version": entry.version,
                "publisher": entry.publisher,
                "status": entry.status,
                "manifestHash": entry.manifest_hash,
                "generationEpoch": entry.generation_epoch,
                "requestedCapabilities": entry.requested_capabilities,
                "grantedCapabilities": entry.granted_capabilities,
                "compatibility": { "contract": "hsm-extension/1", "desktop": "company-os-desktop" },
                "reviewed": true,
                "rollback": true,
            })
        })
        .collect::<Vec<_>>();
    Ok(Json(
        json!({ "schema": STORE_SCHEMA, "companyId": company_id, "count": extensions.len(), "extensions": extensions }),
    ))
}

async fn inspect_extension(
    State(st): State<ConsoleState>,
    Path((company_id, extension_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Query(query): Query<VersionQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    authorize_read(pool, company_id, &headers).await?;
    let Some(entry) =
        registry_row(pool, company_id, &extension_id, query.version.as_deref()).await?
    else {
        return Err(error(StatusCode::NOT_FOUND, "extension version not found"));
    };
    let requested = string_set(&entry.requested_capabilities);
    let granted = string_set(&entry.granted_capabilities);
    let manifest_requested = permission_names(&entry.manifest);
    let missing = requested.difference(&granted).cloned().collect::<Vec<_>>();
    let excess = granted.difference(&requested).cloned().collect::<Vec<_>>();
    let artifacts: Vec<(SqlxJson<Value>,)> = sqlx::query_as(
        "SELECT row_to_json(artifact)::jsonb FROM company_extension_artifacts artifact WHERE company_id=$1 AND extension_row_id=$2 AND deleted_at IS NULL ORDER BY created_at DESC",
    )
    .bind(company_id)
    .bind(entry.id)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("extension_center.inspection.artifacts", e))?;
    let mcp: Vec<(SqlxJson<Value>,)> = sqlx::query_as(
        "SELECT row_to_json(declaration)::jsonb FROM company_extension_mcp_declarations declaration WHERE company_id=$1 AND extension_row_id=$2 ORDER BY created_at DESC",
    )
    .bind(company_id)
    .bind(entry.id)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("extension_center.inspection.mcp", e))?;
    let contributions: Vec<(SqlxJson<Value>,)> = sqlx::query_as(
        "SELECT row_to_json(contribution)::jsonb FROM company_extension_broker_contributions contribution WHERE company_id=$1 AND extension_row_id=$2 ORDER BY created_at DESC",
    )
    .bind(company_id)
    .bind(entry.id)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("extension_center.inspection.contributions", e))?;
    let dependencies = dependency_check(pool, company_id, &entry.manifest).await?;
    let manifest = safe_manifest(&entry.manifest);
    Ok(Json(json!({
        "schema": INSPECTION_SCHEMA,
        "companyId": company_id,
        "extension": {
            "id": entry.id,
            "extensionId": entry.extension_id,
            "version": entry.version,
            "publisher": entry.publisher,
            "status": entry.status,
            "manifestHash": entry.manifest_hash,
            "generationEpoch": entry.generation_epoch,
            "signaturePresent": entry.manifest.get("signature").is_some(),
            "signer": entry.manifest.get("signer").and_then(Value::as_str),
        },
        // `contract` is the redacted, declarative manifest view.  The desktop
        // projection deliberately drops the raw `manifest` key so this name
        // makes the credential-free boundary explicit.
        "contract": manifest,
        "permissions": {
            "manifestRequested": manifest_requested,
            "requested": requested,
            "granted": granted,
            "missing": missing,
            "excess": excess,
        },
        "dependencies": dependencies,
        "artifacts": artifacts.into_iter().map(|row| safe_manifest(&(row.0).0)).collect::<Vec<_>>(),
        "mcpDeclarations": mcp.into_iter().map(|row| safe_manifest(&(row.0).0)).collect::<Vec<_>>(),
        "brokerContributions": contributions.into_iter().map(|row| safe_manifest(&(row.0).0)).collect::<Vec<_>>(),
    })))
}

async fn debug_extension(
    State(st): State<ConsoleState>,
    Path((company_id, extension_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Query(query): Query<VersionQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    authorize_read(pool, company_id, &headers).await?;
    let Some(entry) =
        registry_row(pool, company_id, &extension_id, query.version.as_deref()).await?
    else {
        return Err(error(StatusCode::NOT_FOUND, "extension version not found"));
    };
    let health: Option<(SqlxJson<Value>,)> = sqlx::query_as(
        "SELECT row_to_json(health)::jsonb FROM company_extension_runtime_health health WHERE company_id=$1 AND extension_row_id=$2",
    )
    .bind(company_id)
    .bind(entry.id)
    .fetch_optional(pool)
    .await
    .map_err(|e| db_err("extension_center.debug.health", e))?;
    Ok(Json(json!({
        "schema": DEBUG_SCHEMA,
        "companyId": company_id,
        "readOnly": true,
        "extensionId": entry.extension_id,
        "version": entry.version,
        "status": entry.status,
        "generationEpoch": entry.generation_epoch,
        "manifestHash": entry.manifest_hash,
        "ui": entry.manifest.pointer("/spec/ui").map(safe_manifest),
        "debugSnapshot": {
            "lifecycle": { "status": entry.status, "generationEpoch": entry.generation_epoch },
            "health": health.map(|value| safe_manifest(&(value.0).0)),
            "inspection": format!("/api/company/companies/{company_id}/extensions/{}/inspection", entry.extension_id),
        },
    })))
}

async fn declare_mcp(
    State(st): State<ConsoleState>,
    Path((company_id, extension_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Json(request): Json<McpDeclarationRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    validate_text("name", &request.name, 128)?;
    validate_text("transport", &request.transport, 32)?;
    if !matches!(request.transport.as_str(), "stdio" | "streamable_http") {
        return Err(invalid("transport must be stdio or streamable_http"));
    }
    if request.transport == "streamable_http" {
        let endpoint = request
            .endpoint
            .as_deref()
            .ok_or_else(|| invalid("streamable_http requires endpoint"))?;
        let parsed =
            url::Url::parse(endpoint).map_err(|_| invalid("endpoint must be a valid URL"))?;
        if !matches!(parsed.scheme(), "https" | "http")
            || parsed.username() != ""
            || parsed.password().is_some()
        {
            return Err(invalid(
                "endpoint must be an http(s) URL without embedded credentials",
            ));
        }
    } else if request.command.as_deref().is_none_or(str::is_empty) {
        return Err(invalid("stdio requires command"));
    }
    if request
        .args
        .iter()
        .any(|arg| arg.bytes().any(|byte| byte.is_ascii_control()))
        || request
            .env_refs
            .iter()
            .any(|env| env.bytes().any(|byte| byte.is_ascii_control()))
    {
        return Err(invalid("MCP args and envRefs must be non-control strings"));
    }
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("extension_center.mcp.begin", e))?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, "company_os:extensions")
        .await?;
    let (actor, governance) = super::tool_catalog::require_governed_principal_tx(
        &mut tx,
        company_id,
        &headers,
        "company_os:extensions",
    )
    .await?;
    let (row_id, status, epoch) = extension_row_id(
        &mut tx,
        company_id,
        &extension_id,
        &request.version,
        request.expected_generation_epoch,
    )
    .await?;
    if !matches!(status.as_str(), "reviewed" | "trusted") {
        return Err(error(
            StatusCode::FORBIDDEN,
            "MCP declarations require a reviewed or trusted extension",
        ));
    }
    let declaration_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_extension_mcp_declarations
          (company_id, extension_row_id, extension_id, extension_version, name,
           transport, endpoint, command, args, env_refs, requested_capabilities)
          VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11) RETURNING declaration_id"#,
    )
    .bind(company_id)
    .bind(row_id)
    .bind(&extension_id)
    .bind(&request.version)
    .bind(&request.name)
    .bind(&request.transport)
    .bind(&request.endpoint)
    .bind(&request.command)
    .bind(SqlxJson(json!(request.args)))
    .bind(SqlxJson(json!(request.env_refs)))
    .bind(SqlxJson(json!(request.requested_capabilities)))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("extension_center.mcp.insert", e))?;
    let receipt = super::tool_catalog::record_governed_receipt_returning_id_tx(&mut tx, company_id, &actor, "extension_mcp_declaration_registered", "company_extension_mcp_declaration", &declaration_id.to_string(), json!({"extensionId": extension_id, "version": request.version, "broker": "company_os", "generationEpoch": epoch}), &governance).await?;
    sqlx::query("UPDATE company_extension_mcp_declarations SET receipt_id=$2, updated_at=now() WHERE declaration_id=$1").bind(declaration_id).bind(receipt).execute(&mut *tx).await.map_err(|e| db_err("extension_center.mcp.receipt", e))?;
    tx.commit()
        .await
        .map_err(|e| db_err("extension_center.mcp.commit", e))?;
    Ok(Json(
        json!({"schema": MCP_SCHEMA, "companyId": company_id, "declarationId": declaration_id, "extensionId": extension_id, "version": request.version, "status": "pending_policy", "broker": "company_os", "receiptId": receipt}),
    ))
}

async fn list_mcp_declarations(
    State(st): State<ConsoleState>,
    Path((company_id, extension_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Query(query): Query<VersionQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    authorize_read(pool, company_id, &headers).await?;
    let rows: Vec<(SqlxJson<Value>,)> = sqlx::query_as(
        "SELECT row_to_json(declaration)::jsonb FROM company_extension_mcp_declarations declaration WHERE company_id=$1 AND extension_id=$2 AND ($3::text IS NULL OR extension_version=$3) ORDER BY created_at DESC",
    ).bind(company_id).bind(&extension_id).bind(query.version).fetch_all(pool).await.map_err(|e| db_err("extension_center.mcp.list", e))?;
    Ok(Json(
        json!({"schema": MCP_SCHEMA, "companyId": company_id, "count": rows.len(), "declarations": rows.into_iter().map(|row| safe_manifest(&(row.0).0)).collect::<Vec<_>>() }),
    ))
}

async fn declare_broker_contribution(
    State(st): State<ConsoleState>,
    Path((company_id, extension_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Json(request): Json<BrokerContributionRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    if !matches!(request.kind.as_str(), "wasi_hostcall" | "gpui_surface") {
        return Err(invalid("kind must be wasi_hostcall or gpui_surface"));
    }
    validate_text("contractSchema", &request.contract_schema, 256)?;
    if request
        .capabilities
        .iter()
        .any(|value| value.trim().is_empty() || value.len() > 256)
    {
        return Err(invalid("capabilities must be bounded identifiers"));
    }
    let broker = if request.kind == "wasi_hostcall" {
        "company_os_wasi"
    } else {
        "company_os_gpui"
    };
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("extension_center.broker.begin", e))?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, "company_os:extensions")
        .await?;
    let (actor, governance) = super::tool_catalog::require_governed_principal_tx(
        &mut tx,
        company_id,
        &headers,
        "company_os:extensions",
    )
    .await?;
    let (row_id, status, epoch) = extension_row_id(
        &mut tx,
        company_id,
        &extension_id,
        &request.version,
        request.expected_generation_epoch,
    )
    .await?;
    if !matches!(status.as_str(), "reviewed" | "trusted") {
        return Err(error(
            StatusCode::FORBIDDEN,
            "broker contributions require a reviewed or trusted extension",
        ));
    }
    // A GPUI contribution is a declarative surface descriptor.  Native dynamic
    // libraries never enter this table and cannot be loaded by the desktop.
    let contribution_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_extension_broker_contributions (company_id,extension_row_id,extension_id,extension_version,kind,contract_schema,capabilities,broker) VALUES ($1,$2,$3,$4,$5,$6,$7,$8) RETURNING contribution_id",
    ).bind(company_id).bind(row_id).bind(&extension_id).bind(&request.version).bind(&request.kind).bind(&request.contract_schema).bind(SqlxJson(json!(request.capabilities))).bind(broker).fetch_one(&mut *tx).await.map_err(|e| db_err("extension_center.broker.insert", e))?;
    let receipt = super::tool_catalog::record_governed_receipt_returning_id_tx(&mut tx, company_id, &actor, "extension_broker_contribution_registered", "company_extension_broker_contribution", &contribution_id.to_string(), json!({"extensionId": extension_id, "version": request.version, "kind": request.kind, "broker": broker, "generationEpoch": epoch}), &governance).await?;
    sqlx::query("UPDATE company_extension_broker_contributions SET receipt_id=$2, updated_at=now() WHERE contribution_id=$1").bind(contribution_id).bind(receipt).execute(&mut *tx).await.map_err(|e| db_err("extension_center.broker.receipt", e))?;
    tx.commit()
        .await
        .map_err(|e| db_err("extension_center.broker.commit", e))?;
    Ok(Json(
        json!({"schema": BROKER_SCHEMA, "companyId": company_id, "contributionId": contribution_id, "extensionId": extension_id, "version": request.version, "kind": request.kind, "broker": broker, "surface": if request.kind == "gpui_surface" { "declarative" } else { "component" }, "status": "pending_policy", "receiptId": receipt}),
    ))
}

async fn link_dev_extension(
    State(st): State<ConsoleState>,
    Path((company_id, extension_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Json(request): Json<DevLinkRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    if std::env::var("HSM_COMPANY_EXTENSION_DEV_MODE")
        .ok()
        .as_deref()
        != Some("1")
    {
        return Err(error(
            StatusCode::FORBIDDEN,
            "development extension linking is disabled by policy",
        ));
    }
    safe_path(&request.source_path)?;
    let digest = validate_sha256(&request.source_digest, "sourceDigest")?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("extension_center.dev.begin", e))?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, "company_os:extensions")
        .await?;
    let (actor, governance) = super::tool_catalog::require_governed_principal_tx(
        &mut tx,
        company_id,
        &headers,
        "company_os:extensions",
    )
    .await?;
    let (row_id, status, epoch) = extension_row_id(
        &mut tx,
        company_id,
        &extension_id,
        &request.version,
        request.expected_generation_epoch,
    )
    .await?;
    if matches!(status.as_str(), "revoked" | "disabled" | "quarantined") {
        return Err(error(
            StatusCode::FORBIDDEN,
            "disabled or quarantined extensions cannot be dev-linked",
        ));
    }
    let link_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_extension_dev_links
          (company_id,extension_row_id,extension_id,extension_version,source_path,source_digest,hot_reload,actor)
          VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
          ON CONFLICT (company_id,extension_id,extension_version,source_path)
          DO UPDATE SET source_digest=EXCLUDED.source_digest, hot_reload=EXCLUDED.hot_reload, status='linked', actor=EXCLUDED.actor, updated_at=now()
          RETURNING link_id"#,
    ).bind(company_id).bind(row_id).bind(&extension_id).bind(&request.version).bind(&request.source_path).bind(&digest).bind(request.hot_reload).bind(&actor).fetch_one(&mut *tx).await.map_err(|e| db_err("extension_center.dev.insert", e))?;
    let receipt = super::tool_catalog::record_governed_receipt_returning_id_tx(&mut tx, company_id, &actor, "extension_dev_linked", "company_extension_dev_link", &link_id.to_string(), json!({"extensionId": extension_id, "version": request.version, "sourceDigest": digest, "hotReload": request.hot_reload, "generationEpoch": epoch}), &governance).await?;
    tx.commit()
        .await
        .map_err(|e| db_err("extension_center.dev.commit", e))?;
    Ok(Json(
        json!({"schema": DEV_LINK_SCHEMA, "companyId": company_id, "linkId": link_id, "extensionId": extension_id, "version": request.version, "sourceDigest": digest, "hotReload": request.hot_reload, "status": "linked", "validation": "host_brokered", "receiptId": receipt}),
    ))
}

async fn set_safe_mode(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(request): Json<SafeModeRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    if request.enabled && request.reason.as_deref().is_none_or(str::is_empty) {
        return Err(invalid("enabling safe mode requires a reason"));
    }
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("extension_center.safe_mode.begin", e))?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, "company_os:extensions")
        .await?;
    let (actor, governance) = super::tool_catalog::require_governed_principal_tx(
        &mut tx,
        company_id,
        &headers,
        "company_os:extensions",
    )
    .await?;
    sqlx::query(
        "INSERT INTO company_extension_runtime_controls (company_id,safe_mode,reason,actor) VALUES ($1,$2,$3,$4) ON CONFLICT (company_id) DO UPDATE SET safe_mode=EXCLUDED.safe_mode, reason=EXCLUDED.reason, actor=EXCLUDED.actor, updated_at=now()",
    ).bind(company_id).bind(request.enabled).bind(&request.reason).bind(&actor).execute(&mut *tx).await.map_err(|e| db_err("extension_center.safe_mode.upsert", e))?;
    let receipt = super::tool_catalog::record_governed_receipt_returning_id_tx(
        &mut tx,
        company_id,
        &actor,
        "extension_safe_mode_changed",
        "company_extension_runtime_control",
        &company_id.to_string(),
        json!({"safeMode": request.enabled, "reason": request.reason}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("extension_center.safe_mode.commit", e))?;
    Ok(Json(
        json!({"schema": RUNTIME_SCHEMA, "companyId": company_id, "safeMode": request.enabled, "reason": request.reason, "receiptId": receipt}),
    ))
}

async fn record_crash(
    State(st): State<ConsoleState>,
    Path((company_id, extension_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Json(request): Json<CrashReportRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("extension_center.crash.begin", e))?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, "company_os:extensions")
        .await?;
    let (actor, governance) = super::tool_catalog::require_governed_principal_tx(
        &mut tx,
        company_id,
        &headers,
        "company_os:extensions",
    )
    .await?;
    let (row_id, status, epoch) = extension_row_id(
        &mut tx,
        company_id,
        &extension_id,
        &request.version,
        request.expected_generation_epoch,
    )
    .await?;
    let crash_count: i32 = sqlx::query_scalar(
        r#"INSERT INTO company_extension_runtime_health
             (company_id,extension_row_id,extension_id,extension_version,crash_count,last_crash_at,last_reason)
           VALUES ($1,$2,$3,$4,1,now(),$5)
           ON CONFLICT (company_id,extension_row_id) DO UPDATE
             SET crash_count=company_extension_runtime_health.crash_count+1,
                 last_crash_at=now(), last_reason=EXCLUDED.last_reason, updated_at=now()
           RETURNING crash_count"#,
    ).bind(company_id).bind(row_id).bind(&extension_id).bind(&request.version).bind(&request.reason).fetch_one(&mut *tx).await.map_err(|e| db_err("extension_center.crash.upsert", e))?;
    let mut quarantined = false;
    if crash_count >= CRASH_LOOP_THRESHOLD
        && matches!(status.as_str(), "staged" | "reviewed" | "trusted")
    {
        super::extension_trust::transition_extension_tx(
            &mut tx,
            company_id,
            row_id,
            "quarantined",
            None,
            Some(epoch),
        )
        .await
        .map_err(admission_error)?;
        sqlx::query("UPDATE company_extension_runtime_health SET quarantined_at=now(), updated_at=now() WHERE company_id=$1 AND extension_row_id=$2").bind(company_id).bind(row_id).execute(&mut *tx).await.map_err(|e| db_err("extension_center.crash.quarantine", e))?;
        quarantined = true;
    }
    let receipt = super::tool_catalog::record_governed_receipt_returning_id_tx(&mut tx, company_id, &actor, if quarantined { "extension_crash_loop_quarantined" } else { "extension_runtime_crash_recorded" }, "company_extension_runtime_health", &row_id.to_string(), json!({"extensionId": extension_id, "version": request.version, "crashCount": crash_count, "quarantined": quarantined, "reason": request.reason}), &governance).await?;
    tx.commit()
        .await
        .map_err(|e| db_err("extension_center.crash.commit", e))?;
    Ok(Json(
        json!({"schema": RUNTIME_SCHEMA, "companyId": company_id, "extensionId": extension_id, "version": request.version, "crashCount": crash_count, "quarantined": quarantined, "receiptId": receipt}),
    ))
}

async fn runtime_projection(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<Value, (StatusCode, Json<Value>)> {
    let control: Option<(bool, Option<String>, Option<String>, DateTime<Utc>)> = sqlx::query_as(
        "SELECT safe_mode, reason, actor, updated_at FROM company_extension_runtime_controls WHERE company_id=$1",
    ).bind(company_id).fetch_optional(pool).await.map_err(|e| db_err("extension_center.runtime.control", e))?;
    let health: Vec<(SqlxJson<Value>,)> = sqlx::query_as(
        "SELECT row_to_json(health)::jsonb FROM company_extension_runtime_health health WHERE company_id=$1 ORDER BY crash_count DESC, updated_at DESC",
    ).bind(company_id).fetch_all(pool).await.map_err(|e| db_err("extension_center.runtime.health", e))?;
    let safe_mode = control.as_ref().is_some_and(|control| control.0);
    Ok(json!({
        "schema": RUNTIME_SCHEMA,
        "companyId": company_id,
        "safeMode": safe_mode,
        "reason": control.as_ref().and_then(|value| value.1.clone()),
        "actor": control.as_ref().and_then(|value| value.2.clone()),
        "updatedAt": control.as_ref().map(|value| value.3),
        "thirdPartyExtensionsDisabled": safe_mode,
        "crashLoops": health.iter().map(|value| safe_manifest(&(value.0).0)).collect::<Vec<_>>(),
    }))
}

fn env_flag(name: &str) -> Option<bool> {
    std::env::var(name)
        .ok()
        .and_then(|value| match value.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => Some(true),
            "0" | "false" | "no" | "off" => Some(false),
            _ => None,
        })
}

/// Report host-side harness wiring without executing a harness or returning a
/// configured path.  A missing optional policy file is surfaced as
/// `not_configured`, not mistaken for a passing external health check.
fn harness_health() -> Value {
    let policy_path = std::env::var_os("HSM_COMPANY_OS_HARNESS_POLICY_PATH");
    let policy_file_present = policy_path
        .as_deref()
        .is_some_and(|path| FsPath::new(path).is_file());
    let configured = policy_path.is_some()
        || std::env::var_os("HSM_COMPANY_OS_HARNESS_URL").is_some()
        || std::env::var_os("HSM_HARNESS_VERIFICATION_HARD").is_some();
    let enabled = env_flag("HSM_COMPANY_OS_HARNESS_ENABLED").unwrap_or(true);
    json!({
        "ok": enabled,
        "configured": configured,
        "enabled": enabled,
        "status": if !enabled { "disabled" } else if configured { "configured" } else { "host_managed" },
        "policyFilePresent": policy_file_present,
    })
}

/// OMP is an optional desktop/tooling integration.  The doctor reports the
/// broker wiring and extension-root presence, but never loads or executes an
/// extension as part of a health request.
fn omp_health() -> Value {
    let root = std::env::var_os("HSM_OMP_EXTENSIONS_DIR")
        .or_else(|| std::env::var_os("OMP_EXTENSIONS_DIR"));
    let root_present = root
        .as_deref()
        .is_some_and(|path| FsPath::new(path).is_dir());
    let configured = root.is_some() || std::env::var_os("HSM_OMP_ENABLED").is_some();
    let enabled = env_flag("HSM_OMP_ENABLED").unwrap_or(configured);
    json!({
        "ok": enabled && (root_present || configured),
        "configured": configured,
        "enabled": enabled,
        "status": if !enabled { "disabled" } else if root_present { "ready" } else if configured { "configured" } else { "not_configured" },
        "extensionRootPresent": root_present,
    })
}

/// Aggregate the durable policy/grant ledgers under the tenant RLS context.
/// Counts are intentionally enough for an operator diagnosis; no grant body,
/// token, policy JSON, or principal identifier crosses the doctor boundary.
async fn policy_grant_health(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<Value, (StatusCode, Json<Value>)> {
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db_err("extension_center.doctor.policy.begin", error))?;
    let token_counts: (i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE revoked = false AND expires_at > now()),
                count(*) FILTER (WHERE revoked = true OR expires_at <= now())
           FROM company_extension_capability_tokens
          WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| db_err("extension_center.doctor.policy.tokens", error))?;
    let authority_counts: (i64, i64, i64) = sqlx::query_as(
        "SELECT count(*),
                count(*) FILTER (WHERE health_status = 'healthy'),
                count(*) FILTER (WHERE jsonb_array_length(policy_denials) > 0)
           FROM company_extension_provider_authority
          WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| db_err("extension_center.doctor.policy.authority", error))?;
    let policy_decisions: Vec<(String, i64)> = sqlx::query_as(
        "SELECT decision, count(*)
           FROM company_extension_effect_policies
          WHERE company_id=$1
          GROUP BY decision
          ORDER BY decision",
    )
    .bind(company_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|error| db_err("extension_center.doctor.policy.decisions", error))?;
    tx.commit()
        .await
        .map_err(|error| db_err("extension_center.doctor.policy.commit", error))?;

    Ok(json!({
        "ok": true,
        "activeTokens": token_counts.0,
        "expiredOrRevokedTokens": token_counts.1,
        "providerAuthorities": authority_counts.0,
        "healthyProviderAuthorities": authority_counts.1,
        "authoritiesWithDenials": authority_counts.2,
        "effectPolicies": policy_decisions.into_iter().map(|(decision, count)| (decision, json!(count))).collect::<Map<String, Value>>(),
    }))
}

async fn extension_runtime(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    authorize_read(pool, company_id, &headers).await?;
    Ok(Json(runtime_projection(pool, company_id).await?))
}

async fn extension_doctor(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    authorize_read(pool, company_id, &headers).await?;
    let runtime = runtime_projection(pool, company_id).await?;
    let counts: Vec<(String, i64)> = sqlx::query_as(
        "SELECT status, count(*) FROM company_extensions WHERE company_id=$1 GROUP BY status ORDER BY status",
    ).bind(company_id).fetch_all(pool).await.map_err(|e| db_err("extension_center.doctor.status", e))?;
    let mcp_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_extension_mcp_declarations WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(|e| db_err("extension_center.doctor.mcp", e))?;
    let contribution_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_extension_broker_contributions WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(|e| db_err("extension_center.doctor.broker", e))?;
    let dev_link_count: i64 = sqlx::query_scalar("SELECT count(*) FROM company_extension_dev_links WHERE company_id=$1 AND status IN ('linked','reloaded')").bind(company_id).fetch_one(pool).await.map_err(|e| db_err("extension_center.doctor.dev", e))?;
    let crash_loop_count: i64 = sqlx::query_scalar("SELECT count(*) FROM company_extension_runtime_health WHERE company_id=$1 AND crash_count >= $2").bind(company_id).bind(CRASH_LOOP_THRESHOLD).fetch_one(pool).await.map_err(|e| db_err("extension_center.doctor.crashes", e))?;
    let policy_grants = policy_grant_health(pool, company_id).await?;
    let harnesses = harness_health();
    let omp = omp_health();
    let safe_mode = runtime
        .get("safeMode")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let signed_admission_configured =
        std::env::var_os("HSM_COMPANY_EXTENSION_TRUSTED_SIGNERS").is_some();
    let healthy = !safe_mode
        && crash_loop_count == 0
        && signed_admission_configured
        && harnesses
            .get("ok")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    Ok(Json(json!({
        "schema": DOCTOR_SCHEMA,
        "companyId": company_id,
        "healthy": healthy,
        "checks": {
            "registry": { "ok": true, "statuses": counts.into_iter().map(|(status, count)| (status, json!(count))).collect::<Map<String, Value>>() },
            "signedAdmission": { "ok": signed_admission_configured, "configured": signed_admission_configured },
            "harnesses": harnesses,
            "omp": omp,
            "policyGrants": policy_grants,
            "mcpBroker": { "ok": true, "declarations": mcp_count },
            "wasiGpuiBroker": { "ok": true, "contributions": contribution_count },
            "devLinks": { "enabled": std::env::var("HSM_COMPANY_EXTENSION_DEV_MODE").ok().as_deref() == Some("1"), "active": dev_link_count },
            "runtime": { "ok": crash_loop_count == 0, "crashLoops": crash_loop_count, "safeMode": safe_mode },
        },
        "runtime": runtime,
        "remediation": if healthy { Value::Null } else { json!(["Review the failing check before enabling third-party extensions."]) },
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_manifest_removes_credentials_but_keeps_permission_names() {
        let value = json!({
            "signature": "secret-signature",
            "spec": { "permissions": { "secrets": ["crm.oauth"] }, "token": "bearer" },
        });
        let safe = safe_manifest(&value);
        assert!(safe.get("signature").is_none());
        assert!(safe.pointer("/spec/token").is_none());
        assert_eq!(
            safe.pointer("/spec/permissions/secrets/0")
                .and_then(Value::as_str),
            Some("crm.oauth")
        );
    }

    #[test]
    fn digest_and_paths_fail_closed() {
        assert!(validate_sha256(&format!("sha256:{}", "A".repeat(64)), "digest").is_ok());
        assert!(validate_sha256("sha1:abc", "digest").is_err());
        assert!(safe_path("/tmp/extension.wasm").is_ok());
        assert!(safe_path("../extension.wasm").is_err());
    }

    fn signed_admission(package_digest: Option<&str>, artifact_digest: &str) -> AdmissionRequest {
        use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
        use ed25519_dalek::{Signer, SigningKey, Verifier};

        let key = SigningKey::from_bytes(&[7_u8; 32]);
        let mut manifest = json!({
            "apiVersion": "hsm.extension.manifest.v1",
            "kind": "Extension",
            "metadata": { "id": "acme.salesforce", "version": "2.1.0", "publisher": "acme" },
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
            },
            "signer": "acme-signing-key"
        });
        if let Some(digest) = package_digest {
            manifest["metadata"]["digest"] = json!(digest);
        }
        let signed_bytes = super::super::extension_trust::canonical_manifest_bytes(&manifest);
        let signature = key.sign(&signed_bytes);
        key.verifying_key()
            .verify(&signed_bytes, &signature)
            .expect("fixture manifest carries a valid detached signature");
        manifest["signature"] = json!(BASE64.encode(signature.to_bytes()));
        AdmissionRequest {
            manifest,
            artifact_id: Uuid::nil(),
            artifact_digest: artifact_digest.to_owned(),
            artifact_size_bytes: 4096,
            artifact_media_type: "application/wasm".into(),
            mode: None,
            expected_current_version: None,
            public_listing: false,
        }
    }

    fn refusal_reason_code(
        result: Result<ValidatedAdmission, (StatusCode, Json<Value>)>,
    ) -> String {
        let (status, Json(body)) = result
            .err()
            .expect("admission must refuse an unbound signed manifest");
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "body: {body}");
        body["reason_code"].as_str().unwrap_or_default().to_owned()
    }

    #[test]
    fn signed_manifest_with_mismatched_package_digest_is_refused() {
        let signed_for = format!("sha256:{}", "a".repeat(64));
        let substituted = format!("sha256:{}", "b".repeat(64));
        let request = signed_admission(Some(&signed_for), &substituted);
        assert_eq!(
            refusal_reason_code(validate_admission_request(&request)),
            "extension_package_digest_mismatch"
        );
    }

    #[test]
    fn signed_manifest_without_package_digest_is_refused() {
        let request = signed_admission(None, &format!("sha256:{}", "b".repeat(64)));
        assert_eq!(
            refusal_reason_code(validate_admission_request(&request)),
            "extension_package_digest_missing"
        );
    }

    #[test]
    fn signed_manifest_bound_to_package_digest_passes_request_checks() {
        let request = signed_admission(
            Some(&format!("sha256:{}", "c".repeat(64))),
            &format!("sha256:{}", "C".repeat(64)),
        );
        let admitted = validate_admission_request(&request)
            .unwrap_or_else(|(_, Json(body))| panic!("bound manifest refused: {body}"));
        assert_eq!(admitted.digest, format!("sha256:{}", "c".repeat(64)));
        assert_eq!(
            (admitted.extension_id.as_str(), admitted.version.as_str()),
            ("acme.salesforce", "2.1.0")
        );
    }

    #[test]
    fn signed_manifest_must_name_the_admitted_package_digest() {
        let package = format!("sha256:{}", "a".repeat(64));
        let other = format!("sha256:{}", "b".repeat(64));
        let manifest = |digest: Option<&str>| {
            let mut metadata = json!({"id": "crm", "version": "1.0.0", "publisher": "acme"});
            if let Some(digest) = digest {
                metadata["digest"] = json!(digest);
            }
            json!({"metadata": metadata})
        };

        let unbound = require_signed_package_binding(&manifest(None), &package)
            .expect_err("a manifest without metadata.digest must not admit any package");
        assert_eq!(unbound.0, StatusCode::BAD_REQUEST);

        let swapped = require_signed_package_binding(&manifest(Some(&other)), &package)
            .expect_err("a signed manifest must not admit a different package digest");
        assert_eq!(swapped.0, StatusCode::CONFLICT);

        let upper = format!("sha256:{}", "A".repeat(64));
        assert!(
            require_signed_package_binding(&manifest(Some(&upper)), &package).is_ok(),
            "the declared digest binds the package regardless of hex case"
        );
    }

    #[test]
    fn crash_threshold_is_explicit() {
        assert_eq!(CRASH_LOOP_THRESHOLD, 3);
    }

    #[test]
    fn dependency_version_matcher_is_bounded_and_explicit() {
        assert!(dependency_version_satisfies("1.2.3", None));
        assert!(dependency_version_satisfies("1.2.3", Some("1.2.3")));
        assert!(dependency_version_satisfies("1.2.9", Some("1.2.*")));
        assert!(dependency_version_satisfies("2.4.0", Some("^2.0")));
        assert!(!dependency_version_satisfies("3.0.0", Some("^2.0")));
        assert!(!dependency_version_satisfies("1.2.3", Some("2.0.0")));
    }
}
