//! Durable registry and HTTP boundary for universal Company OS packs.
//!
//! The registry stores immutable descriptive manifests plus a mutable
//! activation binding. It never turns a pack declaration into authority:
//! connector availability, data scopes, policy, and principal identity are
//! supplied by this host and passed through `company_os_core::pack`.

use axum::{
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::get,
    Json, Router,
};
use chrono::Utc;
use company_os_core::pack::{
    compile_context_bundle, AuthenticatedCompanyContext, ContextSource, InstalledPack,
    PackResolutionError, COMPANY_OS_VERSION, DEFAULT_CONTEXT_MAX_BYTES, DEFAULT_CONTEXT_MAX_TOKENS,
    DEFAULT_CONTEXT_TTL_SECONDS,
};
use hsm_api_contract::{PackContextBundle, PackManifest, PackManifestError, PackSensitivity};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use sqlx::PgPool;
use std::collections::{BTreeSet, HashSet};
use std::fmt::{Display, Formatter};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{db_err, no_db, verify_company};

pub(crate) const PACK_REGISTRY_SCHEMA: &str = "hsm.company_os.pack_registry.v1";
const MAX_CONTENT_FILE_BYTES: usize = 131_072;
const MAX_CONTENT_FILES: usize = 256;
const MAX_CONTENT_BYTES: usize = 2 * 1024 * 1024;
const MAX_RENDERED_PACK_CONTEXT_BYTES: usize = 64 * 1024;

#[derive(Debug)]
pub(crate) enum PackRegistryError {
    Database(sqlx::Error),
    InvalidManifest(PackManifestError),
    InvalidStoredManifest(String),
    InvalidContent(String),
    Resolution(PackResolutionError),
    CompanyNotFound,
    Serialization(String),
}

impl Display for PackRegistryError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Database(error) => write!(formatter, "database: {error}"),
            Self::InvalidManifest(error) => write!(formatter, "manifest: {error}"),
            Self::InvalidStoredManifest(error) => write!(formatter, "stored manifest: {error}"),
            Self::InvalidContent(error) => write!(formatter, "content: {error}"),
            Self::Resolution(error) => write!(formatter, "resolution: {error}"),
            Self::CompanyNotFound => write!(formatter, "company not found"),
            Self::Serialization(error) => write!(formatter, "serialization: {error}"),
        }
    }
}

impl std::error::Error for PackRegistryError {}

impl From<sqlx::Error> for PackRegistryError {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error)
    }
}

impl From<PackManifestError> for PackRegistryError {
    fn from(error: PackManifestError) -> Self {
        Self::InvalidManifest(error)
    }
}

impl From<PackResolutionError> for PackRegistryError {
    fn from(error: PackResolutionError) -> Self {
        Self::Resolution(error)
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InstallPackBody {
    manifest: PackManifest,
    #[serde(default = "default_active")]
    active: bool,
    #[serde(default)]
    priority: i32,
    /// Optional UTF-8 pack files. Only paths declared by the manifest are
    /// accepted, and secret-looking files/markers are refused.
    #[serde(default)]
    files: Vec<PackFileUpload>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PackFileUpload {
    path: String,
    text: String,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ResolveQuery {
    task: String,
    #[serde(default)]
    locale: Option<String>,
    #[serde(default)]
    role: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct PackContentBlock {
    pub(crate) pack_id: String,
    pub(crate) pack_version: String,
    pub(crate) path: String,
    pub(crate) text: String,
    pub(crate) digest: String,
    pub(crate) bytes: u64,
}

/// Result used by the task LLM-context surface. A missing task match is a
/// normal state; a malformed or blocked installed pack is retained as a
/// diagnostic rather than silently discarded.
#[derive(Debug)]
pub(crate) struct TaskPackContext {
    pub(crate) task: Option<String>,
    pub(crate) bundle: Option<PackContextBundle>,
    pub(crate) addon: String,
    pub(crate) resolution_error: Option<String>,
}

fn default_active() -> bool {
    true
}

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/packs",
            get(list_packs).post(install_pack),
        )
        .route(
            "/api/company/companies/:company_id/packs/resolve",
            get(resolve_pack_context),
        )
}

fn invalid_response(message: impl Into<String>) -> (StatusCode, Json<Value>) {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({"error": message.into(), "code": "invalid_pack"})),
    )
}

fn registry_error_response(error: PackRegistryError) -> (StatusCode, Json<Value>) {
    match error {
        PackRegistryError::Database(error) => db_err("company os pack registry", error),
        PackRegistryError::CompanyNotFound => (
            StatusCode::NOT_FOUND,
            Json(json!({"error":"company not found"})),
        ),
        PackRegistryError::InvalidManifest(error) => invalid_response(error.to_string()),
        PackRegistryError::InvalidStoredManifest(error) => invalid_response(error),
        PackRegistryError::InvalidContent(error) => invalid_response(error),
        PackRegistryError::Serialization(error) => invalid_response(error),
        PackRegistryError::Resolution(error) => (
            StatusCode::CONFLICT,
            Json(json!({
                "error": error.to_string(),
                "code": "pack_resolution_refused",
            })),
        ),
    }
}

fn pack_manifest_from_json(value: Value) -> Result<PackManifest, PackRegistryError> {
    let manifest: PackManifest = serde_json::from_value(value)
        .map_err(|error| PackRegistryError::InvalidStoredManifest(error.to_string()))?;
    manifest.validate()?;
    Ok(manifest)
}

fn manifest_digest(manifest: &PackManifest) -> Result<String, PackRegistryError> {
    manifest
        .canonical_digest()
        .map_err(PackRegistryError::InvalidManifest)
}

fn content_digest(text: &str) -> String {
    format!("sha256:{:x}", Sha256::digest(text.as_bytes()))
}

fn is_secret_looking_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.starts_with('.')
        || lower.contains(".env")
        || lower.contains("secret")
        || lower.contains("credential")
        || lower.contains("private_key")
        || lower.ends_with(".pem")
        || lower.ends_with(".key")
}

fn contains_secret_marker(text: &str) -> bool {
    text.lines().any(|line| {
        let lower = line.to_ascii_lowercase();
        [
            "api_key=",
            "api-key:",
            "access_token=",
            "access-token:",
            "client_secret=",
            "client-secret:",
            "password=",
            "password:",
            "private_key=",
            "private-key:",
            "bearer ",
        ]
        .iter()
        .any(|marker| lower.contains(marker))
    })
}

fn upload_content(
    manifest: &PackManifest,
    files: &[PackFileUpload],
) -> Result<Value, PackRegistryError> {
    if files.len() > MAX_CONTENT_FILES {
        return Err(PackRegistryError::InvalidContent(format!(
            "at most {MAX_CONTENT_FILES} files may be supplied"
        )));
    }
    let declared = manifest.content.paths().into_iter().collect::<HashSet<_>>();
    let mut seen = HashSet::new();
    let mut total = 0usize;
    let mut content = Map::new();
    for file in files {
        if !declared.contains(&file.path) {
            return Err(PackRegistryError::InvalidContent(format!(
                "file '{}' is not declared in manifest.content",
                file.path
            )));
        }
        if !seen.insert(file.path.clone()) {
            return Err(PackRegistryError::InvalidContent(format!(
                "duplicate file '{}'",
                file.path
            )));
        }
        if is_secret_looking_path(&file.path) {
            return Err(PackRegistryError::InvalidContent(format!(
                "secret-looking file '{}' is not accepted",
                file.path
            )));
        }
        if file.text.len() > MAX_CONTENT_FILE_BYTES {
            return Err(PackRegistryError::InvalidContent(format!(
                "file '{}' exceeds {MAX_CONTENT_FILE_BYTES} bytes",
                file.path
            )));
        }
        if file.text.chars().any(|character| {
            character == '\0'
                || (character.is_control() && !matches!(character, '\n' | '\r' | '\t'))
        }) {
            return Err(PackRegistryError::InvalidContent(format!(
                "file '{}' contains unsupported control characters",
                file.path
            )));
        }
        if contains_secret_marker(&file.text) {
            return Err(PackRegistryError::InvalidContent(format!(
                "file '{}' contains a secret-looking marker",
                file.path
            )));
        }
        total = total.saturating_add(file.text.len());
        if total > MAX_CONTENT_BYTES {
            return Err(PackRegistryError::InvalidContent(format!(
                "pack content exceeds {MAX_CONTENT_BYTES} bytes"
            )));
        }
        content.insert(file.path.clone(), Value::String(file.text.clone()));
    }
    Ok(Value::Object(content))
}

async fn list_packs(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    // Installed manifests are company data; the transport bearer alone does
    // not bind this read to the company.
    super::http_ops::require_company_read_principal(pool, company_id, &headers).await?;
    verify_company(pool, company_id).await?;
    super::http_ops::require_company_read_principal(pool, company_id, &headers).await?;
    let rows = sqlx::query_as::<
        _,
        (
            Uuid,
            String,
            String,
            SqlxJson<Value>,
            String,
            Option<bool>,
            Option<i32>,
            Option<String>,
        ),
    >(
        r#"SELECT v.id,v.pack_id,v.pack_version,v.manifest,v.manifest_digest,
                  b.active,b.priority,b.installed_by
             FROM public.company_os_pack_versions v
             LEFT JOIN public.company_os_pack_bindings b
               ON b.company_id=v.company_id AND b.pack_version_id=v.id
            WHERE v.company_id=$1
            ORDER BY v.pack_id,v.pack_version DESC"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|error| db_err("list company os packs", error))?;

    let mut packs = Vec::with_capacity(rows.len());
    for (id, pack_id, version, manifest_json, digest, active, priority, installed_by) in rows {
        let manifest = pack_manifest_from_json(manifest_json.0).map_err(registry_error_response)?;
        let expected = manifest_digest(&manifest).map_err(registry_error_response)?;
        if expected != digest {
            return Err(registry_error_response(
                PackRegistryError::InvalidStoredManifest(format!(
                    "manifest {pack_id}@{version} has a digest mismatch"
                )),
            ));
        }
        packs.push(json!({
            "id": id,
            "packId": pack_id,
            "version": version,
            "manifest": manifest,
            "manifestDigest": digest,
            "active": active.unwrap_or(false),
            "priority": priority.unwrap_or(0),
            "installedBy": installed_by,
        }));
    }
    Ok(Json(json!({
        "schema": PACK_REGISTRY_SCHEMA,
        "companyId": company_id,
        "packs": packs,
    })))
}

async fn install_pack(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<InstallPackBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    admission.require_company(company_id)?;
    body.manifest
        .validate()
        .map_err(|error| registry_error_response(PackRegistryError::InvalidManifest(error)))?;
    let content = upload_content(&body.manifest, &body.files).map_err(registry_error_response)?;
    let digest = manifest_digest(&body.manifest).map_err(registry_error_response)?;

    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_err("install company os pack", error))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;

    let manifest_value = serde_json::to_value(&body.manifest).map_err(|error| {
        registry_error_response(PackRegistryError::Serialization(error.to_string()))
    })?;
    let inserted_id: Option<Uuid> = sqlx::query_scalar(
        r#"INSERT INTO public.company_os_pack_versions
                 (company_id,pack_id,pack_version,manifest,manifest_digest,content,published_by)
           VALUES($1,$2,$3,$4,$5,$6,$7)
           ON CONFLICT(company_id,pack_id,pack_version) DO NOTHING
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(&body.manifest.id)
    .bind(&body.manifest.version)
    .bind(SqlxJson(manifest_value))
    .bind(&digest)
    .bind(SqlxJson(content.clone()))
    .bind(&actor)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| db_err("insert company os pack", error))?;

    let (pack_version_id, stored_digest, stored_content): (Uuid, String, SqlxJson<Value>) =
        if let Some(id) = inserted_id {
            (id, digest.clone(), SqlxJson(content.clone()))
        } else {
            sqlx::query_as(
                r#"SELECT id,manifest_digest,content
                     FROM public.company_os_pack_versions
                    WHERE company_id=$1 AND pack_id=$2 AND pack_version=$3"#,
            )
            .bind(company_id)
            .bind(&body.manifest.id)
            .bind(&body.manifest.version)
            .fetch_one(&mut *tx)
            .await
            .map_err(|error| db_err("read existing company os pack", error))?
        };
    if stored_digest != digest || stored_content.0 != content {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error":"this pack version already exists with different immutable content",
                "code":"pack_version_immutable_conflict",
            })),
        ));
    }

    if body.active {
        sqlx::query(
            r#"UPDATE public.company_os_pack_bindings b
                  SET active=false
                FROM public.company_os_pack_versions v
               WHERE b.company_id=$1
                 AND b.pack_version_id=v.id
                 AND v.company_id=$1
                 AND v.pack_id=$2
                 AND b.pack_version_id<>$3"#,
        )
        .bind(company_id)
        .bind(&body.manifest.id)
        .bind(pack_version_id)
        .execute(&mut *tx)
        .await
        .map_err(|error| db_err("deactivate previous company os pack", error))?;
    }
    sqlx::query(
        r#"INSERT INTO public.company_os_pack_bindings
                 (company_id,pack_version_id,active,priority,installed_by)
           VALUES($1,$2,$3,$4,$5)
           ON CONFLICT(company_id,pack_version_id) DO UPDATE
             SET active=EXCLUDED.active,priority=EXCLUDED.priority,
                 installed_by=EXCLUDED.installed_by"#,
    )
    .bind(company_id)
    .bind(pack_version_id)
    .bind(body.active)
    .bind(body.priority)
    .bind(&actor)
    .execute(&mut *tx)
    .await
    .map_err(|error| db_err("bind company os pack", error))?;

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "company_os_pack_installed",
        "company_os_pack",
        &format!("{}@{}", body.manifest.id, body.manifest.version),
        json!({
            "manifest_digest": digest,
            "active": body.active,
            "priority": body.priority,
            "content_files": body.files.len(),
            "authority": "host_derived",
        }),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| db_err("commit company os pack", error))?;

    Ok((
        StatusCode::OK,
        Json(json!({
            "schema": PACK_REGISTRY_SCHEMA,
            "companyId": company_id,
            "packId": body.manifest.id,
            "version": body.manifest.version,
            "packVersionId": pack_version_id,
            "manifestDigest": digest,
            "active": body.active,
            "priority": body.priority,
            "contentFiles": body.files.len(),
            "authority": "Company OS host",
        })),
    ))
}

#[derive(sqlx::FromRow)]
struct CompanyResolutionRow {
    slug: String,
    industry: Option<String>,
    metadata: SqlxJson<Value>,
}

async fn company_resolution_row(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<CompanyResolutionRow, PackRegistryError> {
    sqlx::query_as::<_, CompanyResolutionRow>(
        r#"SELECT c.slug,p.industry,c.metadata
             FROM public.companies c
             LEFT JOIN public.company_profiles p ON p.company_id=c.id
            WHERE c.id=$1"#,
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await?
    .ok_or(PackRegistryError::CompanyNotFound)
}

async fn load_active_installed_packs(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<Vec<InstalledPack>, PackRegistryError> {
    let rows = sqlx::query_as::<_, (SqlxJson<Value>, String, bool, i32)>(
        r#"SELECT v.manifest,v.manifest_digest,b.active,b.priority
             FROM public.company_os_pack_versions v
             JOIN public.company_os_pack_bindings b
               ON b.company_id=v.company_id AND b.pack_version_id=v.id
            WHERE v.company_id=$1 AND b.active=true
            ORDER BY b.priority DESC,v.pack_id,v.pack_version DESC"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    let mut installed = Vec::with_capacity(rows.len());
    for (manifest_json, stored_digest, active, priority) in rows {
        let manifest = pack_manifest_from_json(manifest_json.0)?;
        let expected = manifest_digest(&manifest)?;
        if expected != stored_digest {
            return Err(PackRegistryError::InvalidStoredManifest(format!(
                "manifest {} has a digest mismatch",
                manifest.identity()
            )));
        }
        installed.push(InstalledPack {
            manifest,
            active,
            priority,
        });
    }
    Ok(installed)
}

async fn load_active_pack_content(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<Vec<PackContentBlock>, PackRegistryError> {
    let rows = sqlx::query_as::<_, (String, String, SqlxJson<Value>)>(
        r#"SELECT v.pack_id,v.pack_version,v.content
             FROM public.company_os_pack_versions v
             JOIN public.company_os_pack_bindings b
               ON b.company_id=v.company_id AND b.pack_version_id=v.id
            WHERE v.company_id=$1 AND b.active=true
            ORDER BY v.pack_id,v.pack_version"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    let mut blocks = Vec::new();
    for (pack_id, pack_version, content) in rows {
        let Some(object) = content.0.as_object() else {
            return Err(PackRegistryError::InvalidContent(format!(
                "content for {pack_id}@{pack_version} is not an object"
            )));
        };
        for (path, text) in object {
            let Some(text) = text.as_str() else {
                return Err(PackRegistryError::InvalidContent(format!(
                    "content file {pack_id}@{pack_version}/{path} is not UTF-8 text"
                )));
            };
            blocks.push(PackContentBlock {
                pack_id: pack_id.clone(),
                pack_version: pack_version.clone(),
                path: path.clone(),
                text: text.to_owned(),
                digest: content_digest(text),
                bytes: text.len() as u64,
            });
        }
    }
    blocks.sort_by(|left, right| {
        left.pack_id
            .cmp(&right.pack_id)
            .then_with(|| left.pack_version.cmp(&right.pack_version))
            .then_with(|| left.path.cmp(&right.path))
    });
    Ok(blocks)
}

fn locale_from_metadata(metadata: &Value) -> String {
    [
        "/company_branding/locale",
        "/company_branding/language",
        "/document_brand_profile/invoice_format/primary_language",
        "/document_brand_profile/invoice_format/languages/0",
    ]
    .iter()
    .find_map(|pointer| metadata.pointer(pointer).and_then(Value::as_str))
    .map(str::trim)
    .filter(|locale| !locale.is_empty())
    .unwrap_or("en-CA")
    .to_owned()
}

async fn available_connectors(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<BTreeSet<String>, PackRegistryError> {
    let rows = sqlx::query_as::<_, (String, String)>(
        r#"SELECT connector_key,provider_key
             FROM public.company_connectors
            WHERE company_id=$1 AND status IN ('configured','active')"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    let mut connectors = BTreeSet::new();
    for (connector_key, provider_key) in rows {
        if !connector_key.trim().is_empty() {
            connectors.insert(connector_key);
        }
        if !provider_key.trim().is_empty() {
            connectors.insert(provider_key);
        }
    }
    Ok(connectors)
}

fn source_scope_set(sources: &[ContextSource]) -> BTreeSet<String> {
    sources
        .iter()
        .filter_map(|source| source.scope.clone())
        .collect()
}

async fn compile_for_company_with_packs(
    pool: &PgPool,
    company_id: Uuid,
    principal_id: &str,
    task: &str,
    role: Option<&str>,
    locale: Option<&str>,
    mut sources: Vec<ContextSource>,
    installed_packs: Vec<InstalledPack>,
    content_blocks: &[PackContentBlock],
) -> Result<Option<PackContextBundle>, PackRegistryError> {
    if installed_packs.is_empty() {
        return Ok(None);
    }
    for block in content_blocks {
        sources.push(ContextSource {
            kind: "pack_content".into(),
            id: format!("{}@{}/{}", block.pack_id, block.pack_version, block.path),
            digest: block.digest.clone(),
            bytes: block.bytes,
            scope: None,
            sensitivity: PackSensitivity::Internal,
        });
    }
    let company = company_resolution_row(pool, company_id).await?;
    let locale = locale
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| locale_from_metadata(&company.metadata.0));
    let available_connectors = available_connectors(pool, company_id).await?;
    let permitted_data_scopes = source_scope_set(&sources);
    let request = company_os_core::pack::PackResolutionRequest {
        company: AuthenticatedCompanyContext {
            company_id: company_id.to_string(),
            principal_id: principal_id.to_owned(),
            company_aliases: BTreeSet::from([company.slug]),
            industry: company.industry,
            locale,
            role: role.map(str::to_owned),
            active_pack_ids: BTreeSet::new(),
            available_connectors,
            permitted_data_scopes,
            // Policy identities are host-owned. The task context endpoint does
            // not synthesize a policy digest, so the bundle records the gap.
            policies: Vec::new(),
        },
        company_os_version: COMPANY_OS_VERSION.to_owned(),
        task: task.to_owned(),
        installed_packs,
        now: Utc::now(),
        ttl_seconds: DEFAULT_CONTEXT_TTL_SECONDS,
        max_context_bytes: DEFAULT_CONTEXT_MAX_BYTES,
        max_context_tokens: DEFAULT_CONTEXT_MAX_TOKENS,
        sensitivity: PackSensitivity::Internal,
        sources,
    };
    match compile_context_bundle(&request) {
        Ok(bundle) => Ok(Some(bundle)),
        Err(PackResolutionError::NoMatchingPack { .. }) => Ok(None),
        Err(error) => Err(PackRegistryError::Resolution(error)),
    }
}

fn normalized_words(value: &str) -> BTreeSet<String> {
    value
        .chars()
        .map(|character| match character {
            'à' | 'â' | 'ä' | 'á' | 'ã' | 'À' | 'Â' | 'Ä' | 'Á' | 'Ã' => 'a',
            'ç' | 'Ç' => 'c',
            'è' | 'é' | 'ê' | 'ë' | 'È' | 'É' | 'Ê' | 'Ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' | 'Ì' | 'Í' | 'Î' | 'Ï' => 'i',
            'ñ' | 'Ñ' => 'n',
            'ò' | 'ó' | 'ô' | 'ö' | 'õ' | 'Ò' | 'Ó' | 'Ô' | 'Ö' | 'Õ' => 'o',
            'ù' | 'ú' | 'û' | 'ü' | 'Ù' | 'Ú' | 'Û' | 'Ü' => 'u',
            'ÿ' | 'Ÿ' => 'y',
            other => other,
        })
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character.to_ascii_lowercase()
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split_whitespace()
        .map(ToOwned::to_owned)
        .collect()
}

fn task_domain_words(task: &str) -> BTreeSet<String> {
    let words = normalized_words(task);
    if words.contains("invoice") || words.contains("facture") {
        return BTreeSet::from_iter(
            ["invoice", "facture", "billing", "bill"]
                .into_iter()
                .map(str::to_owned),
        );
    }
    if words.contains("maintenance") || words.contains("repair") {
        return BTreeSet::from_iter(
            ["maintenance", "repair", "reparation", "chute", "dechet"]
                .into_iter()
                .map(str::to_owned),
        );
    }
    if words.contains("proposal") || words.contains("offering") {
        return BTreeSet::from_iter(
            ["proposal", "offering", "offer", "proposition"]
                .into_iter()
                .map(str::to_owned),
        );
    }
    if words.contains("minutes") || (words.contains("board") && words.contains("meeting")) {
        return BTreeSet::from_iter(
            [
                "minutes",
                "proces",
                "verbal",
                "compte",
                "rendu",
                "meeting",
                "rencontre",
                "reunion",
            ]
            .into_iter()
            .map(str::to_owned),
        );
    }
    if words.contains("meeting") {
        return BTreeSet::from_iter(
            ["meeting", "rencontre", "reunion", "summary", "resume"]
                .into_iter()
                .map(str::to_owned),
        );
    }
    words
}

fn task_context_words(task: &str) -> BTreeSet<String> {
    let words = normalized_words(task);
    if words.contains("board") || words.contains("syndicat") {
        return BTreeSet::from_iter(
            ["board", "syndicat", "condo", "copropriete", "conseil"]
                .into_iter()
                .map(str::to_owned),
        );
    }
    BTreeSet::new()
}

/// Deterministic, explainable task matching for task titles/specifications.
/// Explicit API callers should pass the canonical task ID; this fallback is
/// only used by the existing task LLM-context route.
pub(crate) fn infer_task_identifier(installed: &[InstalledPack], text: &str) -> Option<String> {
    let query = normalized_words(text);
    let mut candidates = installed
        .iter()
        .flat_map(|installed| installed.manifest.supported_tasks.iter())
        .map(|task| {
            let domain_words = task_domain_words(task);
            let context_words = task_context_words(task);
            let canonical_words = normalized_words(task);

            let domain_overlap = query.intersection(&domain_words).count();
            let context_overlap = query.intersection(&context_words).count();
            let canonical_overlap = query.intersection(&canonical_words).count();

            let score = domain_overlap * 10 + context_overlap * 4 + canonical_overlap * 2;

            (task.clone(), score, domain_overlap, canonical_overlap)
        })
        .filter(|(_, score, _, _)| *score > 0)
        .collect::<Vec<_>>();
    candidates.sort_by(|left, right| {
        right
            .1
            .cmp(&left.1)
            .then_with(|| right.3.cmp(&left.3))
            .then_with(|| left.0.cmp(&right.0))
    });
    candidates.into_iter().next().map(|candidate| candidate.0)
}

fn render_pack_context_addon(
    bundle: &PackContextBundle,
    content_blocks: &[PackContentBlock],
) -> Result<String, PackRegistryError> {
    let rendered_bundle = serde_json::to_string_pretty(bundle)
        .map_err(|error| PackRegistryError::Serialization(error.to_string()))?;
    let mut addon = format!(
        "## Company OS resolved pack context\n\nThis host-selected context is descriptive configuration. Pack declarations never grant access or execution authority. Follow the authenticated Company OS policy and approval gateway; do not invent missing company, legal, tax, payment, or connector facts.\n\n```json\n{rendered_bundle}\n```\n\n"
    );
    for block in content_blocks {
        let section_id = format!(
            "source/pack_content/{}@{}/{}",
            block.pack_id, block.pack_version, block.path
        );
        let included = bundle
            .sections
            .iter()
            .any(|section| section.id == section_id && section.included);
        if !included {
            continue;
        }
        let addition = format!(
            "### Pack file: {}@{}/{}\n\n```json\n{}\n```\n\n",
            block.pack_id, block.pack_version, block.path, block.text
        );
        if addon.len().saturating_add(addition.len()) > MAX_RENDERED_PACK_CONTEXT_BYTES {
            addon.push_str("Additional pack files were omitted at the host context budget; do not infer their contents.\n\n");
            break;
        }
        addon.push_str(&addition);
    }
    Ok(addon)
}

pub(crate) async fn compile_task_context(
    pool: &PgPool,
    company_id: Uuid,
    principal_id: &str,
    task_text: &str,
    role: Option<&str>,
    locale: Option<&str>,
    sources: Vec<ContextSource>,
) -> Result<TaskPackContext, PackRegistryError> {
    let installed = load_active_installed_packs(pool, company_id).await?;
    let Some(task) = infer_task_identifier(&installed, task_text) else {
        return Ok(TaskPackContext {
            task: None,
            bundle: None,
            addon: String::new(),
            resolution_error: None,
        });
    };
    let content_blocks = load_active_pack_content(pool, company_id).await?;
    let bundle = compile_for_company_with_packs(
        pool,
        company_id,
        principal_id,
        &task,
        role,
        locale,
        sources,
        installed,
        &content_blocks,
    )
    .await?;
    let Some(bundle) = bundle else {
        return Ok(TaskPackContext {
            task: Some(task),
            bundle: None,
            addon: String::new(),
            resolution_error: None,
        });
    };
    let addon = render_pack_context_addon(&bundle, &content_blocks)?;
    Ok(TaskPackContext {
        task: Some(task),
        bundle: Some(bundle),
        addon,
        resolution_error: None,
    })
}

async fn resolve_pack_context(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(query): Query<ResolveQuery>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    // The resolved addon can carry internal pack file text, so only a
    // principal of this company may compile it.
    super::http_ops::require_company_read_principal(pool, company_id, &headers).await?;
    verify_company(pool, company_id).await?;
    super::http_ops::require_company_read_principal(pool, company_id, &headers).await?;
    let task = query.task.trim();
    if task.is_empty() || task.len() > 256 || task.chars().any(char::is_control) {
        return Err(invalid_response(
            "task must be a bounded non-empty identifier",
        ));
    }
    let installed = load_active_installed_packs(pool, company_id)
        .await
        .map_err(registry_error_response)?;
    let content_blocks = load_active_pack_content(pool, company_id)
        .await
        .map_err(registry_error_response)?;
    let bundle = compile_for_company_with_packs(
        pool,
        company_id,
        "company-os/pack-resolver",
        task,
        query.role.as_deref(),
        query.locale.as_deref(),
        Vec::new(),
        installed,
        &content_blocks,
    )
    .await
    .map_err(registry_error_response)?;
    let addon = bundle
        .as_ref()
        .map(|bundle| render_pack_context_addon(bundle, &content_blocks))
        .transpose()
        .map_err(registry_error_response)?
        .unwrap_or_default();
    Ok(Json(json!({
        "schema": PACK_REGISTRY_SCHEMA,
        "companyId": company_id,
        "task": task,
        "mode": "diagnostic_only",
        "status": if bundle.is_some() { "resolved" } else { "no_matching_pack" },
        "bundle": bundle,
        "addon": addon,
        "execution": "not_performed",
    })))
}

pub(crate) fn text_source(
    kind: &str,
    id: impl Into<String>,
    scope: Option<&str>,
    text: &str,
) -> ContextSource {
    ContextSource {
        kind: kind.to_owned(),
        id: id.into(),
        digest: content_digest(text),
        bytes: text.len() as u64,
        scope: scope.map(ToOwned::to_owned),
        sensitivity: PackSensitivity::Internal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use company_os_core::pack::InstalledPack;
    use hsm_api_contract::{PackContentRefs, PACK_KIND, PACK_MANIFEST_SCHEMA};
    use std::collections::BTreeMap;

    fn manifest(id: &str, task: &str) -> PackManifest {
        PackManifest {
            schema: PACK_MANIFEST_SCHEMA.into(),
            kind: PACK_KIND.into(),
            id: id.into(),
            version: "1.0.0".into(),
            publisher: "test".into(),
            name: id.into(),
            description: None,
            company_ids: Vec::new(),
            industries: Vec::new(),
            roles: Vec::new(),
            locales: Vec::new(),
            provides: vec!["workflows".into()],
            supported_tasks: vec![task.into()],
            required_approvals: Vec::new(),
            connectors: Vec::new(),
            requires: Vec::new(),
            data_scopes: Vec::new(),
            risk_levels: BTreeMap::new(),
            conflicts_with: Vec::new(),
            compatible_company_os: ">=1.0.0".into(),
            tests: Vec::new(),
            retention: BTreeMap::new(),
            content: PackContentRefs::default(),
            digest: None,
        }
    }

    #[test]
    fn task_inference_is_deterministic_and_explainable() {
        let packs = vec![
            InstalledPack {
                manifest: manifest("meeting", "summarize_meeting"),
                active: true,
                priority: 0,
            },
            InstalledPack {
                manifest: manifest("invoice", "prepare_invoice"),
                active: true,
                priority: 0,
            },
        ];
        assert_eq!(
            infer_task_identifier(&packs, "Préparer la facture du syndicat"),
            Some("prepare_invoice".into())
        );
        assert_eq!(
            infer_task_identifier(&packs, "Compte rendu de la rencontre du conseil"),
            Some("summarize_meeting".into())
        );
    }

    #[test]
    fn uploaded_content_is_declared_bounded_and_secret_free() {
        let mut value = manifest("docs", "prepare_report");
        value.content.document_profiles = vec!["document-profiles/profile.json".into()];
        let accepted = upload_content(
            &value,
            &[PackFileUpload {
                path: "document-profiles/profile.json".into(),
                text: "{\"safe\":true}".into(),
            }],
        )
        .expect("declared content");
        assert_eq!(
            accepted["document-profiles/profile.json"],
            "{\"safe\":true}"
        );
        assert!(upload_content(
            &value,
            &[PackFileUpload {
                path: "document-profiles/profile.json".into(),
                text: "api_key=secret".into(),
            }],
        )
        .is_err());
    }

    #[test]
    fn text_sources_are_digest_addressed() {
        let source = text_source("task", "task-1", Some("tasks.read"), "invoice");
        assert_eq!(source.bytes, 7);
        assert!(source.digest.starts_with("sha256:"));
        assert_eq!(source.scope.as_deref(), Some("tasks.read"));
    }

    /// Seeds an active company agent with a principal token and returns the
    /// headers that authenticate as it.
    async fn read_principal_headers(pool: &PgPool, company_id: Uuid, name: &str) -> HeaderMap {
        let principal_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'worker','active') RETURNING id",
        )
        .bind(company_id)
        .bind(name)
        .fetch_one(pool)
        .await
        .expect("seed principal");
        let token = format!("hsmp_pack_read_{}", Uuid::new_v4().simple());
        sqlx::query(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,$2,$3,'test','company_agent',$4)",
        )
        .bind(company_id)
        .bind(name)
        .bind(super::super::work_package_governance::hash_principal_token(&token))
        .bind(principal_id)
        .execute(pool)
        .await
        .expect("seed principal token");
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().expect("principal token header"),
        );
        headers
    }

    fn resolve_query() -> ResolveQuery {
        ResolveQuery {
            task: "prepare_invoice".into(),
            locale: None,
            role: None,
        }
    }

    /// Installed manifests and the resolved addon (which can carry internal
    /// pack file text) are company data: the shared transport bearer alone
    /// must not read them, only a principal of this company may.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn pack_reads_require_a_principal_of_this_company(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('pack-read','Pack read') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let other_company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('pack-read-other','Other') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed other company");
        let own = read_principal_headers(&pool, company_id, "pack-reader").await;
        let foreign = read_principal_headers(&pool, other_company_id, "foreign-reader").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-pack-read"),
            Some(pool.clone()),
        );

        for headers in [HeaderMap::new(), foreign] {
            let listed = list_packs(State(state.clone()), Path(company_id), headers.clone())
                .await
                .expect_err("pack listing needs a principal of this company");
            assert_eq!(listed.0, StatusCode::UNAUTHORIZED);
            let resolved = resolve_pack_context(
                State(state.clone()),
                Path(company_id),
                Query(resolve_query()),
                headers,
            )
            .await
            .expect_err("pack resolution needs a principal of this company");
            assert_eq!(resolved.0, StatusCode::UNAUTHORIZED);
        }

        let Json(listing) = list_packs(State(state.clone()), Path(company_id), own.clone())
            .await
            .expect("a principal of this company lists its packs");
        assert_eq!(listing["companyId"], json!(company_id));
        let Json(resolution) =
            resolve_pack_context(State(state), Path(company_id), Query(resolve_query()), own)
                .await
                .expect("a principal of this company resolves its pack context");
        assert_eq!(resolution["status"], "no_matching_pack");
    }
}
