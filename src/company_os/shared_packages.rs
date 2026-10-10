//! Governed, company-wide composition of canonical skills and workflows.
//!
//! A shared package is deliberately metadata-only.  It does not execute code,
//! install binaries, or replace the Company Skill / Workflow Definition
//! registries.  Publishing resolves member selectors to immutable identities;
//! execution re-resolves those identities and fails closed on drift.

use axum::{
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{types::Json as SqlxJson, Postgres, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{db_err, no_db, verify_company};

pub(crate) const SHARED_PACKAGE_SCHEMA: &str = "hsm.company_os.shared_capability_package.v1";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SharedSkillRef {
    pub id: Uuid,
    pub slug: String,
    pub declared_version: String,
    pub content_hash: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SharedWorkflowRef {
    pub definition_id: Uuid,
    pub version_id: Uuid,
    pub slug: String,
    pub version: i32,
    pub content_hash: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SharedToolRef {
    pub tool_key: String,
    pub contract_hash: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub credential_provider_keys: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub credential_bindings: Vec<super::credential_bindings::CredentialBinding>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SharedPackageManifest {
    pub schema: String,
    pub package_slug: String,
    pub name: String,
    pub description: String,
    pub version: i32,
    pub skill: SharedSkillRef,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<SharedToolRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<SharedWorkflowRef>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ResolvedSharedPackage {
    pub package_id: Uuid,
    pub company_id: Uuid,
    pub manifest_hash: String,
    pub manifest: SharedPackageManifest,
}

impl ResolvedSharedPackage {
    pub(crate) fn primary_skill_slug(&self) -> &str {
        &self.manifest.skill.slug
    }

    pub(crate) fn workflow_execution_ref(
        &self,
    ) -> Option<super::workflow_definitions::WorkflowDefinitionExecutionRef> {
        self.manifest.workflow.as_ref().map(|workflow| {
            super::workflow_definitions::WorkflowDefinitionExecutionRef {
                workflow_definition_id: workflow.definition_id,
                workflow_definition_version_id: workflow.version_id,
                slug: workflow.slug.clone(),
                version: workflow.version,
                content_hash: workflow.content_hash.clone(),
                required: true,
            }
        })
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PublishBody {
    package_slug: String,
    name: String,
    #[serde(default)]
    description: String,
    skill_slug: String,
    #[serde(default)]
    tool_keys: Vec<String>,
    #[serde(default)]
    workflow_definition_id: Option<Uuid>,
    #[serde(default)]
    workflow_version_id: Option<Uuid>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InstallBody {
    #[serde(default)]
    enabled: Option<bool>,
}

#[derive(Debug, Deserialize, Default)]
struct ActiveQuery {
    #[serde(default)]
    agent_id: Option<Uuid>,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum SharedPackageResolutionError {
    #[error("shared package database lookup failed: {0}")]
    Database(#[from] sqlx::Error),
    #[error("{message}")]
    Refused { code: &'static str, message: String },
}

impl SharedPackageResolutionError {
    pub(crate) fn code(&self) -> &'static str {
        match self {
            Self::Database(_) => "shared_package_lookup_failed",
            Self::Refused { code, .. } => code,
        }
    }
}

fn refused(code: &'static str, message: impl Into<String>) -> SharedPackageResolutionError {
    SharedPackageResolutionError::Refused {
        code,
        message: message.into(),
    }
}

fn valid_slug(value: &str) -> bool {
    let value = value.trim();
    !value.is_empty()
        && value.len() <= 128
        && value
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && value
            .as_bytes()
            .last()
            .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn manifest_hash(manifest: &SharedPackageManifest) -> Result<String, serde_json::Error> {
    Ok(format!(
        "sha256:{:x}",
        Sha256::digest(serde_json::to_vec(manifest)?)
    ))
}

fn tool_contract_hash(tool_key: &str, schema: &Value, meta: &Value) -> String {
    let contract = json!({"tool_key":tool_key,"schema":schema,"meta":meta});
    format!(
        "sha256:{:x}",
        Sha256::digest(serde_json::to_vec(&contract).unwrap_or_default())
    )
}

fn tool_credential_contract(
    meta: &Value,
) -> Result<
    (
        Vec<String>,
        Vec<super::credential_bindings::CredentialBinding>,
    ),
    String,
> {
    if meta.get("connection_source").and_then(Value::as_str) == Some("native_oauth") {
        return Ok((Vec::new(), Vec::new()));
    }
    let mut bindings =
        match meta.get("credential_bindings") {
            None => Vec::new(),
            Some(value) => serde_json::from_value::<
                Vec<super::credential_bindings::CredentialBinding>,
            >(value.clone())
            .map_err(|_| "tool credential bindings are invalid".to_string())?
            .into_iter()
            .map(super::credential_bindings::CredentialBinding::normalized)
            .collect(),
        };
    let mut provider_keys = bindings
        .iter()
        .map(|binding| binding.credential_provider_key.clone())
        .collect::<Vec<_>>();
    if bindings.is_empty() {
        let provider_key = meta
            .get("credential_key")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_ascii_lowercase);
        let auth_scheme = meta
            .get("auth_scheme")
            .and_then(Value::as_str)
            .unwrap_or("none");
        if let Some(provider_key) = provider_key.filter(|_| auth_scheme != "none") {
            provider_keys.push(provider_key.clone());
            let target = match auth_scheme {
                "bearer" => Some(
                    super::credential_bindings::CredentialBindingTarget::Header {
                        name: "Authorization".into(),
                        prefix: Some("Bearer ".into()),
                    },
                ),
                "api_key_header" => Some(
                    super::credential_bindings::CredentialBindingTarget::Header {
                        name: meta
                            .get("api_key_header")
                            .and_then(Value::as_str)
                            .unwrap_or("X-API-Key")
                            .to_string(),
                        prefix: None,
                    },
                ),
                "api_key_query" => {
                    Some(super::credential_bindings::CredentialBindingTarget::Query {
                        name: meta
                            .get("api_key_param")
                            .and_then(Value::as_str)
                            .unwrap_or("api_key")
                            .to_string(),
                    })
                }
                _ => None,
            };
            if let Some(target) = target {
                bindings.push(super::credential_bindings::CredentialBinding {
                    credential_provider_key: provider_key,
                    target,
                });
            }
        }
    }
    super::credential_bindings::validate_bindings(&bindings)?;
    provider_keys.sort_unstable();
    provider_keys.dedup();
    Ok((provider_keys, bindings))
}

async fn validate_credential_reference_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    provider_key: &str,
    outbound_url: Option<&str>,
) -> Result<bool, sqlx::Error> {
    let origin = outbound_url.and_then(super::openapi_connector::canonical_origin);
    let exists: bool = if let Some(origin) = origin {
        sqlx::query_scalar(
            r#"SELECT EXISTS(
                 SELECT 1 FROM connector_accounts
                  WHERE company_id=$1
                    AND (lower(provider)=$2 OR lower(credential_provider_key)=$2)
                    AND status='active'
                    AND config_meta->>'connection_source' IS DISTINCT FROM 'native_oauth'
                    AND COALESCE(config_meta->'allowed_origins','[]'::jsonb) ? $3
               )"#,
        )
        .bind(company_id)
        .bind(provider_key)
        .bind(origin)
        .fetch_one(&mut **tx)
        .await?
    } else {
        sqlx::query_scalar(
            r#"SELECT EXISTS(
                 SELECT 1 FROM connector_accounts
                  WHERE company_id=$1
                    AND (lower(provider)=$2 OR lower(credential_provider_key)=$2)
                    AND status='active'
                    AND config_meta->>'connection_source' IS DISTINCT FROM 'native_oauth'
               )"#,
        )
        .bind(company_id)
        .bind(provider_key)
        .fetch_one(&mut **tx)
        .await?
    };
    Ok(exists)
}

fn tool_cost(meta: &Value) -> Option<Value> {
    meta.get("cost").filter(|value| !value.is_null()).cloned()
}

fn tool_capabilities(meta: &Value) -> Vec<String> {
    let mut capabilities = meta
        .get("capabilities")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty() && value.len() <= 120)
        .map(str::to_string)
        .collect::<Vec<_>>();
    capabilities.sort_unstable();
    capabilities.dedup();
    capabilities
}

fn resolution_error_response(error: SharedPackageResolutionError) -> (StatusCode, Json<Value>) {
    match error {
        SharedPackageResolutionError::Database(error) => db_err("resolve shared package", error),
        SharedPackageResolutionError::Refused { code, message } => (
            StatusCode::CONFLICT,
            Json(json!({"error": message, "code": code})),
        ),
    }
}

type PackageRow = (
    Uuid,
    Uuid,
    String,
    String,
    String,
    i32,
    SqlxJson<Value>,
    String,
);

/// Lock only the mutable binding row. Package versions are append-only and
/// the runtime role holds no UPDATE grant on them; PostgreSQL requires UPDATE
/// privilege for any `FOR SHARE`/`FOR UPDATE` target, so locking `p` would make
/// every fresh dispatch fail with a permission error under `hsm_company_runtime`.
async fn active_package_row_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<Option<PackageRow>, sqlx::Error> {
    sqlx::query_as::<_, PackageRow>(
        r#"SELECT p.id,p.company_id,p.slug,p.name,p.description,p.version,p.manifest,p.manifest_hash
             FROM company_shared_package_versions p
             JOIN company_shared_package_bindings b
               ON b.company_id=p.company_id AND b.package_version_id=p.id
            WHERE p.company_id=$1 AND b.enabled=true
            ORDER BY b.updated_at DESC
            LIMIT 1
            FOR SHARE OF b"#,
    )
    .bind(company_id)
    .fetch_optional(&mut **tx)
    .await
}

/// The shared-package catalog is an optional extension to older Company OS
/// databases. Probe both relations before issuing the real catalog query so a
/// pre-migration database is treated as having no active package without
/// poisoning an admission transaction. A partially installed schema remains a
/// database failure and therefore continues to fail closed.
async fn shared_package_schema_is_absent_tx(
    tx: &mut Transaction<'_, Postgres>,
) -> Result<bool, sqlx::Error> {
    let (versions, bindings): (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT to_regclass('public.company_shared_package_versions')::text,\
                to_regclass('public.company_shared_package_bindings')::text",
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok(versions.is_none() && bindings.is_none())
}

/// Resolve an exact immutable package identity for a worker envelope. This is
/// intentionally independent of the mutable rollout binding: recovery must
/// be able to replay the package that was admitted even after an operator
/// installs a newer package, while the member lifecycle/trust checks below
/// still fail closed.
pub(crate) async fn resolve_package_for_execution_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    package_id: Uuid,
) -> Result<ResolvedSharedPackage, SharedPackageResolutionError> {
    let row = sqlx::query_as::<_, PackageRow>(
        r#"SELECT id,company_id,slug,name,description,version,manifest,manifest_hash
             FROM company_shared_package_versions
            WHERE company_id=$1 AND id=$2"#,
    )
    .bind(company_id)
    .bind(package_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(row) = row else {
        return Err(refused(
            "shared_package_missing",
            "shared package no longer exists in this company",
        ));
    };
    resolve_row_tx(tx, company_id, row).await
}

async fn resolve_row_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    row: PackageRow,
) -> Result<ResolvedSharedPackage, SharedPackageResolutionError> {
    let (package_id, row_company_id, slug, name, description, version, manifest_json, stored_hash) =
        row;
    if row_company_id != company_id {
        return Err(refused(
            "shared_package_company_mismatch",
            "shared package belongs to another company",
        ));
    }
    let manifest: SharedPackageManifest = serde_json::from_value(manifest_json.0)
        .map_err(|error| refused("shared_package_manifest_invalid", error.to_string()))?;
    if manifest.schema != SHARED_PACKAGE_SCHEMA
        || manifest.package_slug != slug
        || manifest.name != name
        || manifest.description != description
        || manifest.version != version
    {
        return Err(refused(
            "shared_package_manifest_identity_mismatch",
            "shared package manifest does not match its immutable catalog row",
        ));
    }
    let expected_hash = manifest_hash(&manifest)
        .map_err(|error| refused("shared_package_manifest_invalid", error.to_string()))?;
    if expected_hash != stored_hash {
        return Err(refused(
            "shared_package_manifest_hash_mismatch",
            "shared package manifest hash does not match its immutable catalog row",
        ));
    }

    let mut seen_tools = std::collections::HashSet::new();
    for tool_ref in &manifest.tools {
        if !seen_tools.insert(tool_ref.tool_key.as_str()) {
            return Err(refused(
                "shared_package_tool_duplicate",
                "shared package manifest contains duplicate tool references",
            ));
        }
        let current: Option<(SqlxJson<Value>, SqlxJson<Value>)> = sqlx::query_as(
            r#"SELECT schema,meta FROM company_tool_catalog
                WHERE company_id=$1 AND tool_key=$2 AND active=true"#,
        )
        .bind(company_id)
        .bind(&tool_ref.tool_key)
        .fetch_optional(&mut **tx)
        .await?;
        let Some((schema, meta)) = current else {
            return Err(refused(
                "shared_package_tool_missing",
                "a shared package tool is no longer active in this company",
            ));
        };
        if tool_contract_hash(&tool_ref.tool_key, &schema.0, &meta.0) != tool_ref.contract_hash {
            return Err(refused(
                "shared_package_tool_drift",
                "a shared package tool contract changed after publication",
            ));
        }
        let (credential_provider_keys, credential_bindings) = tool_credential_contract(&meta.0)
            .map_err(|message| refused("shared_package_tool_credentials_invalid", message))?;
        if credential_provider_keys != tool_ref.credential_provider_keys
            || credential_bindings != tool_ref.credential_bindings
            || tool_capabilities(&meta.0) != tool_ref.capabilities
            || tool_cost(&meta.0) != tool_ref.cost
        {
            return Err(refused(
                "shared_package_tool_drift",
                "a shared package tool's credential, capability, or cost declaration changed",
            ));
        }
        let outbound_url = meta.0.get("base_url").and_then(Value::as_str);
        for provider_key in &tool_ref.credential_provider_keys {
            if !validate_credential_reference_tx(tx, company_id, provider_key, outbound_url).await?
            {
                return Err(refused(
                    "shared_package_credential_missing",
                    "a shared package vault reference is missing or no longer authorized for its connector",
                ));
            }
        }
    }

    let skill: Option<(String, String, String, String, SqlxJson<Value>)> = sqlx::query_as(
        r#"SELECT slug,version,content_sha256,lifecycle,metadata
             FROM company_skills WHERE company_id=$1 AND id=$2
             FOR SHARE"#,
    )
    .bind(company_id)
    .bind(manifest.skill.id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((skill_slug, skill_version, skill_hash, lifecycle, metadata)) = skill else {
        return Err(refused(
            "shared_package_skill_missing",
            "shared package skill no longer exists in this company",
        ));
    };
    let trusted = metadata
        .0
        .get("trust_state")
        .and_then(Value::as_str)
        .unwrap_or("reviewed")
        == "trusted";
    let enabled = metadata
        .0
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    if skill_slug != manifest.skill.slug
        || skill_version != manifest.skill.declared_version
        || skill_hash != manifest.skill.content_hash
    {
        return Err(refused(
            "shared_package_skill_drift",
            "shared package skill identity or content hash changed",
        ));
    }
    if lifecycle != "promoted" {
        return Err(refused(
            "shared_package_skill_not_promoted",
            "shared package requires a promoted Company Skill",
        ));
    }
    if !trusted {
        return Err(refused(
            "shared_package_skill_not_trusted",
            "shared package requires a trusted Company Skill",
        ));
    }
    if !enabled {
        return Err(refused(
            "shared_package_skill_disabled",
            "shared package skill is disabled or quarantined",
        ));
    }

    if let Some(workflow) = manifest.workflow.as_ref() {
        let current: Option<(String, i32, String, bool, Option<String>)> = sqlx::query_as(
            r#"SELECT d.slug,v.version,v.definition_hash,d.archived_at IS NULL,
                      (SELECT e.status FROM company_workflow_definition_promotion_events e
                        WHERE e.company_id=v.company_id AND e.definition_id=v.definition_id
                          AND e.version_id=v.id ORDER BY e.sequence DESC LIMIT 1)
                 FROM company_workflow_definitions d
                 JOIN company_workflow_definition_versions v
                   ON v.company_id=d.company_id AND v.definition_id=d.id
                WHERE d.company_id=$1 AND d.id=$2 AND v.id=$3
                FOR UPDATE OF d,v"#,
        )
        .bind(company_id)
        .bind(workflow.definition_id)
        .bind(workflow.version_id)
        .fetch_optional(&mut **tx)
        .await?;
        let Some((workflow_slug, workflow_version, workflow_hash, active, promotion)) = current
        else {
            return Err(refused(
                "shared_package_workflow_missing",
                "shared package workflow no longer exists in this company",
            ));
        };
        if workflow_slug != workflow.slug
            || workflow_version != workflow.version
            || workflow_hash != workflow.content_hash
        {
            return Err(refused(
                "shared_package_workflow_drift",
                "shared package workflow identity or content hash changed",
            ));
        }
        if !active {
            return Err(refused(
                "shared_package_workflow_archived",
                "shared package workflow definition is archived",
            ));
        }
        if promotion.as_deref() != Some("promoted") {
            return Err(refused(
                "shared_package_workflow_not_promoted",
                "shared package requires a promoted workflow definition version",
            ));
        }
    }

    Ok(ResolvedSharedPackage {
        package_id,
        company_id,
        manifest_hash: stored_hash,
        manifest,
    })
}

/// Resolve the active company-wide package. `agent_id` is intentionally part
/// of the seam even though v1 has only company scope; it keeps the caller
/// contract stable for future per-agent overrides without changing execution.
pub(crate) async fn resolve_active_for_execution(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    _agent_id: Uuid,
) -> Result<Option<ResolvedSharedPackage>, SharedPackageResolutionError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    if shared_package_schema_is_absent_tx(&mut tx).await? {
        tx.commit().await?;
        return Ok(None);
    }
    let row = active_package_row_tx(&mut tx, company_id).await?;
    let resolved = match row {
        Some(row) => Some(resolve_row_tx(&mut tx, company_id, row).await?),
        None => None,
    };
    tx.commit().await?;
    Ok(resolved)
}

/// Re-check the same active package inside the worker admission transaction,
/// closing the publish/disable TOCTOU window before the run envelope is saved.
pub(crate) async fn resolve_active_for_execution_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<Option<ResolvedSharedPackage>, SharedPackageResolutionError> {
    if shared_package_schema_is_absent_tx(tx).await? {
        return Ok(None);
    }
    let row = active_package_row_tx(tx, company_id).await?;
    match row {
        Some(row) => Ok(Some(resolve_row_tx(tx, company_id, row).await?)),
        None => Ok(None),
    }
}

async fn list_packages(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let rows = sqlx::query_as::<
        _,
        (
            Uuid,
            String,
            String,
            String,
            i32,
            SqlxJson<Value>,
            String,
            Option<bool>,
            Option<String>,
        ),
    >(
        r#"SELECT p.id,p.slug,p.name,p.description,p.version,p.manifest,p.manifest_hash,
                  b.enabled,b.installed_by
             FROM company_shared_package_versions p
             LEFT JOIN company_shared_package_bindings b
               ON b.company_id=p.company_id AND b.package_version_id=p.id
            WHERE p.company_id=$1
            ORDER BY p.slug,p.version DESC"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|error| db_err("list shared packages", error))?;
    let packages = rows
        .into_iter()
        .map(
            |(id, slug, name, description, version, manifest, hash, enabled, installed_by)| {
                json!({
                    "id": id,
                    "slug": slug,
                    "name": name,
                    "description": description,
                    "version": version,
                    "manifest": manifest.0,
                    "manifestHash": hash,
                    "installed": enabled.is_some(),
                    "enabled": enabled.unwrap_or(false),
                    "installedBy": installed_by,
                    "scope": "company",
                })
            },
        )
        .collect::<Vec<_>>();
    Ok(Json(json!({
        "schema": SHARED_PACKAGE_SCHEMA,
        "companyId": company_id,
        "packages": packages,
    })))
}

async fn active_package(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(query): Query<ActiveQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let resolved =
        resolve_active_for_execution(pool, company_id, query.agent_id.unwrap_or_else(Uuid::nil))
            .await
            .map_err(resolution_error_response)?;
    Ok(Json(json!({
        "schema": SHARED_PACKAGE_SCHEMA,
        "companyId": company_id,
        "agentId": query.agent_id,
        "active": resolved,
    })))
}

async fn publish_package(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<PublishBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    if !valid_slug(&body.package_slug) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"packageSlug must be lowercase kebab-case"})),
        ));
    }
    if body.name.trim().is_empty() || body.name.len() > 200 {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"name is required and must be at most 200 bytes"})),
        ));
    }
    if body.workflow_definition_id.is_some() != body.workflow_version_id.is_some() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(
                json!({"error":"workflowDefinitionId and workflowVersionId must be supplied together"}),
            ),
        ));
    }
    if body.tool_keys.len() > 32
        || body.tool_keys.iter().any(|tool_key| {
            tool_key.trim().is_empty()
                || tool_key.len() > 256
                || tool_key.chars().any(char::is_control)
        })
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"toolKeys must contain at most 32 nonempty tool keys"})),
        ));
    }
    let mut requested_tool_keys = body
        .tool_keys
        .iter()
        .map(|tool_key| tool_key.trim().to_string())
        .collect::<Vec<_>>();
    requested_tool_keys.sort_unstable();
    if requested_tool_keys
        .windows(2)
        .any(|pair| pair[0] == pair[1])
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"toolKeys must not contain duplicates"})),
        ));
    }
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    admission.require_company(company_id)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_err("publish shared package", error))?;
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

    let skill: Option<(Uuid, String, String, String, String, SqlxJson<Value>)> = sqlx::query_as(
        r#"SELECT id,slug,version,content_sha256,lifecycle,metadata
             FROM company_skills WHERE company_id=$1 AND lower(slug)=lower($2)"#,
    )
    .bind(company_id)
    .bind(body.skill_slug.trim())
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| db_err("publish shared package skill lookup", error))?;
    let Some((skill_id, skill_slug, skill_version, skill_hash, lifecycle, metadata)) = skill else {
        return Err((
            StatusCode::CONFLICT,
            Json(
                json!({"error":"skill is not present in this company","code":"shared_package_skill_missing"}),
            ),
        ));
    };
    let trusted = metadata.0.get("trust_state").and_then(Value::as_str) == Some("trusted");
    let enabled = metadata
        .0
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    if lifecycle != "promoted" || !trusted || !enabled {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error":"shared package requires a promoted, trusted, enabled skill",
                "code":"shared_package_skill_not_executable",
                "lifecycle": lifecycle,
                "trusted": trusted,
                "enabled": enabled,
            })),
        ));
    }

    let workflow = if let (Some(definition_id), Some(version_id)) =
        (body.workflow_definition_id, body.workflow_version_id)
    {
        let row: Option<(String, i32, String, Option<String>)> = sqlx::query_as(
            r#"SELECT d.slug,v.version,v.definition_hash,
                      (SELECT e.status FROM company_workflow_definition_promotion_events e
                        WHERE e.company_id=v.company_id AND e.definition_id=v.definition_id
                          AND e.version_id=v.id ORDER BY e.sequence DESC LIMIT 1)
                 FROM company_workflow_definitions d
                 JOIN company_workflow_definition_versions v
                   ON v.company_id=d.company_id AND v.definition_id=d.id
                WHERE d.company_id=$1 AND d.id=$2 AND v.id=$3 AND d.archived_at IS NULL"#,
        )
        .bind(company_id)
        .bind(definition_id)
        .bind(version_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| db_err("publish shared package workflow lookup", error))?;
        let Some((slug, version, content_hash, promotion)) = row else {
            return Err((
                StatusCode::CONFLICT,
                Json(
                    json!({"error":"workflow version is not present or is archived","code":"shared_package_workflow_missing"}),
                ),
            ));
        };
        if promotion.as_deref() != Some("promoted") {
            return Err((
                StatusCode::CONFLICT,
                Json(
                    json!({"error":"workflow version must be promoted before publishing","code":"shared_package_workflow_not_promoted"}),
                ),
            ));
        }
        Some(SharedWorkflowRef {
            definition_id,
            version_id,
            slug,
            version,
            content_hash,
        })
    } else {
        None
    };

    let mut tools = Vec::with_capacity(requested_tool_keys.len());
    for tool_key in &requested_tool_keys {
        let current: Option<(SqlxJson<Value>, SqlxJson<Value>)> = sqlx::query_as(
            r#"SELECT schema,meta FROM company_tool_catalog
                WHERE company_id=$1 AND tool_key=$2 AND active=true"#,
        )
        .bind(company_id)
        .bind(tool_key)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| db_err("publish shared package tool lookup", error))?;
        let Some((schema, meta)) = current else {
            return Err((
                StatusCode::CONFLICT,
                Json(
                    json!({"error":format!("tool {tool_key} is not active in this company"),"code":"shared_package_tool_missing"}),
                ),
            ));
        };
        let (credential_provider_keys, credential_bindings) = tool_credential_contract(&meta.0)
            .map_err(|message| {
                (
                    StatusCode::CONFLICT,
                    Json(json!({"error":message,"code":"shared_package_tool_credentials_invalid"})),
                )
            })?;
        let outbound_url = meta.0.get("base_url").and_then(Value::as_str);
        for provider_key in &credential_provider_keys {
            let exists =
                validate_credential_reference_tx(&mut tx, company_id, provider_key, outbound_url)
                    .await
                    .map_err(|error| db_err("publish shared package credential lookup", error))?;
            if !exists {
                return Err((
                    StatusCode::CONFLICT,
                    Json(
                        json!({"error":format!("vault reference {provider_key} is missing or not authorized for this connector"),"code":"shared_package_credential_missing"}),
                    ),
                ));
            }
        }
        tools.push(SharedToolRef {
            tool_key: tool_key.clone(),
            contract_hash: tool_contract_hash(tool_key, &schema.0, &meta.0),
            capabilities: tool_capabilities(&meta.0),
            cost: tool_cost(&meta.0),
            credential_provider_keys,
            credential_bindings,
        });
    }

    let next_version: i32 = sqlx::query_scalar(
        "SELECT COALESCE(max(version),0)+1 FROM company_shared_package_versions WHERE company_id=$1 AND slug=$2",
    )
    .bind(company_id)
    .bind(body.package_slug.trim())
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| db_err("publish shared package version", error))?;
    let manifest = SharedPackageManifest {
        schema: SHARED_PACKAGE_SCHEMA.into(),
        package_slug: body.package_slug.trim().into(),
        name: body.name.trim().into(),
        description: body.description.trim().into(),
        version: next_version,
        skill: SharedSkillRef {
            id: skill_id,
            slug: skill_slug,
            declared_version: skill_version,
            content_hash: skill_hash,
        },
        tools,
        workflow,
    };
    let hash = manifest_hash(&manifest).map_err(|error| {
        db_err(
            "hash shared package manifest",
            sqlx::Error::Protocol(error.to_string()),
        )
    })?;
    if let Some((existing_id, existing_slug, existing_version)) = sqlx::query_as::<
        _,
        (Uuid, String, i32),
    >(
        "SELECT id,slug,version FROM company_shared_package_versions WHERE company_id=$1 AND manifest_hash=$2 LIMIT 1",
    )
    .bind(company_id)
    .bind(&hash)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| db_err("find shared package duplicate", error))?
    {
        tx.commit().await.map_err(|error| db_err("publish shared package commit", error))?;
        return Ok((
            StatusCode::OK,
            Json(json!({"schema":SHARED_PACKAGE_SCHEMA,"id":existing_id,"slug":existing_slug,"version":existing_version,"manifestHash":hash,"idempotent":true})),
        ));
    }
    let package_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_shared_package_versions
             (company_id,slug,name,description,version,manifest,manifest_hash,published_by)
           VALUES($1,$2,$3,$4,$5,$6,$7,$8) RETURNING id"#,
    )
    .bind(company_id)
    .bind(&manifest.package_slug)
    .bind(&manifest.name)
    .bind(&manifest.description)
    .bind(manifest.version)
    .bind(SqlxJson(serde_json::to_value(&manifest).map_err(
        |error| {
            db_err(
                "serialize shared package",
                sqlx::Error::Protocol(error.to_string()),
            )
        },
    )?))
    .bind(&hash)
    .bind(&actor)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| db_err("insert shared package", error))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "shared_package_published",
        "shared_capability_package",
        &package_id.to_string(),
        json!({"slug":manifest.package_slug,"version":manifest.version,"manifest_hash":hash,"skill":manifest.skill,"workflow":manifest.workflow}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| db_err("publish shared package commit", error))?;
    Ok((
        StatusCode::CREATED,
        Json(
            json!({"schema":SHARED_PACKAGE_SCHEMA,"id":package_id,"slug":manifest.package_slug,"version":manifest.version,"manifestHash":hash,"manifest":manifest}),
        ),
    ))
}

async fn install_package(
    State(st): State<ConsoleState>,
    Path((company_id, package_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<InstallBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    admission.require_company(company_id)?;
    let enabled = body.enabled.unwrap_or(true);
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_err("install shared package", error))?;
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
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM company_shared_package_versions WHERE company_id=$1 AND id=$2)")
        .bind(company_id).bind(package_id).fetch_one(&mut *tx).await
        .map_err(|error| db_err("install shared package lookup", error))?;
    if !exists {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"shared package not found","code":"shared_package_missing"})),
        ));
    }
    if enabled {
        // Do not activate a package that has drifted or been quarantined since
        // publication. Execution rechecks this identity again, but rejecting
        // the rollout here gives the operator an immediate governed outcome.
        resolve_package_for_execution_tx(&mut tx, company_id, package_id)
            .await
            .map_err(resolution_error_response)?;
        sqlx::query("UPDATE company_shared_package_bindings SET enabled=false WHERE company_id=$1 AND package_version_id<>$2")
            .bind(company_id).bind(package_id).execute(&mut *tx).await
            .map_err(|error| db_err("disable previous shared package", error))?;
    }
    sqlx::query(
        r#"INSERT INTO company_shared_package_bindings(company_id,package_version_id,scope,enabled,installed_by)
           VALUES($1,$2,'company',$3,$4)
           ON CONFLICT(company_id,package_version_id) DO UPDATE
             SET enabled=EXCLUDED.enabled,installed_by=EXCLUDED.installed_by"#,
    )
    .bind(company_id).bind(package_id).bind(enabled).bind(&actor).execute(&mut *tx).await
    .map_err(|error| db_err("install shared package binding", error))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        if enabled {
            "shared_package_installed"
        } else {
            "shared_package_disabled"
        },
        "shared_capability_package",
        &package_id.to_string(),
        json!({"scope":"company","enabled":enabled,"applies_to":"all_active_agents"}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| db_err("install shared package commit", error))?;
    Ok(Json(
        json!({"schema":SHARED_PACKAGE_SCHEMA,"packageId":package_id,"enabled":enabled,"scope":"company","appliesTo":"all_active_agents"}),
    ))
}

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/shared-packages",
            get(list_packages),
        )
        .route(
            "/api/company/companies/:company_id/shared-packages/active",
            get(active_package),
        )
        .route(
            "/api/company/companies/:company_id/shared-packages/publish",
            post(publish_package),
        )
        .route(
            "/api/company/companies/:company_id/shared-packages/:package_id/install",
            post(install_package),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest() -> SharedPackageManifest {
        SharedPackageManifest {
            schema: SHARED_PACKAGE_SCHEMA.into(),
            package_slug: "release-assurance".into(),
            name: "Release assurance".into(),
            description: "Shared release checks".into(),
            version: 1,
            skill: SharedSkillRef {
                id: Uuid::from_u128(1),
                slug: "release-audit".into(),
                declared_version: "1.0.0".into(),
                content_hash: "sha256:".to_owned() + &"a".repeat(64),
            },
            tools: Vec::new(),
            workflow: None,
        }
    }

    #[test]
    fn package_manifest_hash_is_deterministic() {
        let value = manifest();
        assert_eq!(
            manifest_hash(&value).unwrap(),
            manifest_hash(&value).unwrap()
        );
        assert!(manifest_hash(&value).unwrap().starts_with("sha256:"));
    }

    #[test]
    fn package_slug_requires_lowercase_kebab_case() {
        assert!(valid_slug("release-assurance"));
        assert!(valid_slug("v1"));
        assert!(!valid_slug("Release-Assurance"));
        assert!(!valid_slug("release_assurance"));
        assert!(!valid_slug("-release"));
        assert!(!valid_slug("release-"));
    }

    #[test]
    fn resolved_package_exposes_primary_skill() {
        let manifest = manifest();
        let resolved = ResolvedSharedPackage {
            package_id: Uuid::from_u128(2),
            company_id: Uuid::from_u128(3),
            manifest_hash: manifest_hash(&manifest).unwrap(),
            manifest,
        };
        assert_eq!(resolved.primary_skill_slug(), "release-audit");
        let value = serde_json::to_value(&resolved).unwrap();
        assert_eq!(value["manifest"]["version"], 1);
    }
}

#[cfg(test)]
mod db_tests {
    use super::*;
    use sqlx::PgPool;

    const SKILL_HASH: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id")
            .bind(slug)
            .bind(slug)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    /// A skill that satisfies every promotion invariant the registry enforces
    /// (`company_skills_promoted_evidence_chk`) plus the trust/enabled metadata
    /// the package resolver reads.
    async fn seed_promoted_skill(pool: &PgPool, company_id: Uuid, slug: &str) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO company_skills
                 (company_id,slug,name,skill_path,version,lifecycle,content_sha256,
                  required_tools,permissions,expected_artifacts,eval_fixtures,
                  promotion_evidence,metadata)
               VALUES($1,$2,$2,'skills/'||$2||'/SKILL.md','1.0.0','promoted',$3,
                      ARRAY['shell'],'["read"]'::jsonb,'["report"]'::jsonb,
                      '["fixture"]'::jsonb,'{"reviewed":true}'::jsonb,
                      '{"trust_state":"trusted","enabled":true}'::jsonb)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(slug)
        .bind(SKILL_HASH)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn seed_promoted_workflow(
        pool: &PgPool,
        company_id: Uuid,
        slug: &str,
    ) -> (Uuid, Uuid, String) {
        let definition_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_workflow_definitions(company_id,slug,created_by) VALUES($1,$2,'test') RETURNING id",
        )
        .bind(company_id)
        .bind(slug)
        .fetch_one(pool)
        .await
        .unwrap();
        let definition_hash = format!("sha256:{}", "b".repeat(64));
        let version_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_workflow_definition_versions
                 (company_id,definition_id,version,source_text,source_hash,
                  definition_hash,compiled_ir,created_by)
               VALUES($1,$2,1,'source',$3,$4,$5,'test') RETURNING id"#,
        )
        .bind(company_id)
        .bind(definition_id)
        .bind(format!("sha256:{}", "a".repeat(64)))
        .bind(&definition_hash)
        .bind(SqlxJson(json!({
            "schema": "hsm.company_os.workflow_definition.v2",
            "name": slug,
            "version": 1,
            "root": {"kind": "task", "id": "work"},
        })))
        .fetch_one(pool)
        .await
        .unwrap();
        for status in ["draft", "candidate", "promoted"] {
            sqlx::query(
                r#"INSERT INTO company_workflow_definition_promotion_events
                     (company_id,definition_id,version_id,status,evidence,created_by)
                   VALUES($1,$2,$3,$4,'{}'::jsonb,'test')"#,
            )
            .bind(company_id)
            .bind(definition_id)
            .bind(version_id)
            .bind(status)
            .execute(pool)
            .await
            .unwrap();
        }
        (definition_id, version_id, definition_hash)
    }

    fn manifest(
        package_slug: &str,
        version: i32,
        skill_id: Uuid,
        skill_slug: &str,
        workflow: Option<SharedWorkflowRef>,
    ) -> SharedPackageManifest {
        SharedPackageManifest {
            schema: SHARED_PACKAGE_SCHEMA.into(),
            package_slug: package_slug.into(),
            name: "Release assurance".into(),
            description: String::new(),
            version,
            skill: SharedSkillRef {
                id: skill_id,
                slug: skill_slug.into(),
                declared_version: "1.0.0".into(),
                content_hash: SKILL_HASH.into(),
            },
            tools: Vec::new(),
            workflow,
        }
    }

    async fn publish(pool: &PgPool, company_id: Uuid, manifest: &SharedPackageManifest) -> Uuid {
        publish_with_hash(
            pool,
            company_id,
            manifest,
            &manifest_hash(manifest).unwrap(),
        )
        .await
    }

    async fn publish_with_hash(
        pool: &PgPool,
        company_id: Uuid,
        manifest: &SharedPackageManifest,
        hash: &str,
    ) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO company_shared_package_versions
                 (company_id,slug,name,description,version,manifest,manifest_hash,published_by)
               VALUES($1,$2,$3,$4,$5,$6,$7,'test') RETURNING id"#,
        )
        .bind(company_id)
        .bind(&manifest.package_slug)
        .bind(&manifest.name)
        .bind(&manifest.description)
        .bind(manifest.version)
        .bind(SqlxJson(serde_json::to_value(manifest).unwrap()))
        .bind(hash)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn install(pool: &PgPool, company_id: Uuid, package_id: Uuid) -> Result<(), sqlx::Error> {
        sqlx::query(
            r#"INSERT INTO company_shared_package_bindings
                 (company_id,package_version_id,scope,enabled,installed_by)
               VALUES($1,$2,'company',true,'test')"#,
        )
        .bind(company_id)
        .bind(package_id)
        .execute(pool)
        .await
        .map(|_| ())
    }

    /// The production Console pool connects as a NOINHERIT login and switches
    /// to `hsm_company_runtime`; resolution must work under that role's grants
    /// and its RLS context, not only as the migration owner.
    async fn resolve_active_as_runtime(
        pool: &PgPool,
        company_id: Uuid,
    ) -> Result<Option<ResolvedSharedPackage>, SharedPackageResolutionError> {
        let mut tx = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_company_runtime")
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query("SELECT company_set_tenant_context($1)")
            .bind(company_id)
            .execute(&mut *tx)
            .await
            .unwrap();
        let resolved = resolve_active_for_execution_tx(&mut tx, company_id).await;
        tx.rollback().await.unwrap();
        resolved
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn active_resolution_treats_absent_optional_schema_as_no_package(pool: PgPool) {
        let company_id = seed_company(&pool, "shared-package-schema-absent").await;
        sqlx::query(
            "DROP TABLE public.company_shared_package_bindings, public.company_shared_package_versions CASCADE",
        )
        .execute(&pool)
        .await
        .unwrap();

        let mut tx = pool.begin().await.unwrap();
        let resolved = resolve_active_for_execution_tx(&mut tx, company_id).await;
        tx.rollback().await.unwrap();

        assert_eq!(resolved.unwrap(), None);
    }

    fn refusal_code(
        result: Result<Option<ResolvedSharedPackage>, SharedPackageResolutionError>,
    ) -> &'static str {
        match result {
            Err(SharedPackageResolutionError::Refused { code, .. }) => code,
            Err(SharedPackageResolutionError::Database(error)) => {
                panic!("expected a governed refusal, got database failure: {error}")
            }
            Ok(resolved) => panic!("expected a refusal, resolved {resolved:?}"),
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn runtime_role_resolves_active_package_and_refuses_member_drift(pool: PgPool) {
        let company_id = seed_company(&pool, "shared-package-runtime").await;
        let skill_id = seed_promoted_skill(&pool, company_id, "release-audit").await;
        let (definition_id, version_id, definition_hash) =
            seed_promoted_workflow(&pool, company_id, "release-flow").await;
        let manifest = manifest(
            "release-assurance",
            1,
            skill_id,
            "release-audit",
            Some(SharedWorkflowRef {
                definition_id,
                version_id,
                slug: "release-flow".into(),
                version: 1,
                content_hash: definition_hash,
            }),
        );
        let package_id = publish(&pool, company_id, &manifest).await;

        assert!(
            resolve_active_as_runtime(&pool, company_id)
                .await
                .expect("no binding resolves cleanly")
                .is_none(),
            "a published but uninstalled package must not apply"
        );

        install(&pool, company_id, package_id).await.unwrap();
        let resolved = resolve_active_as_runtime(&pool, company_id)
            .await
            .expect("runtime role can resolve the active package")
            .expect("installed package is active");
        assert_eq!(resolved.package_id, package_id);
        assert_eq!(resolved.company_id, company_id);
        assert_eq!(resolved.manifest, manifest);
        assert_eq!(resolved.manifest_hash, manifest_hash(&manifest).unwrap());
        assert_eq!(resolved.primary_skill_slug(), "release-audit");
        let workflow_ref = resolved
            .workflow_execution_ref()
            .expect("package carries its workflow");
        assert_eq!(workflow_ref.workflow_definition_version_id, version_id);
        assert!(workflow_ref.required);

        let pool_resolution = resolve_active_for_execution(&pool, company_id, Uuid::nil())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(pool_resolution, resolved);

        // Trust loss on the source skill fails closed at execution time.
        sqlx::query(
            "UPDATE company_skills SET metadata=jsonb_set(metadata,'{trust_state}','\"reviewed\"') WHERE id=$1",
        )
        .bind(skill_id)
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(
            refusal_code(resolve_active_as_runtime(&pool, company_id).await),
            "shared_package_skill_not_trusted"
        );
        sqlx::query(
            "UPDATE company_skills SET metadata=jsonb_set(metadata,'{trust_state}','\"trusted\"') WHERE id=$1",
        )
        .bind(skill_id)
        .execute(&pool)
        .await
        .unwrap();

        // Retiring the skill is refused even though the package row is untouched.
        sqlx::query("UPDATE company_skills SET lifecycle='retired' WHERE id=$1")
            .bind(skill_id)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            refusal_code(resolve_active_as_runtime(&pool, company_id).await),
            "shared_package_skill_not_promoted"
        );
        sqlx::query("UPDATE company_skills SET lifecycle='promoted' WHERE id=$1")
            .bind(skill_id)
            .execute(&pool)
            .await
            .unwrap();
        assert!(resolve_active_as_runtime(&pool, company_id)
            .await
            .unwrap()
            .is_some());

        // Archiving the workflow definition is refused the same way.
        sqlx::query(
            "UPDATE company_workflow_definitions SET archived_at=now(),archived_by='operator' WHERE id=$1",
        )
        .bind(definition_id)
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(
            refusal_code(resolve_active_as_runtime(&pool, company_id).await),
            "shared_package_workflow_archived"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn package_catalog_is_append_only_tenant_scoped_and_single_enabled(pool: PgPool) {
        let company_id = seed_company(&pool, "shared-package-catalog").await;
        let other_company = seed_company(&pool, "shared-package-other").await;
        let skill_id = seed_promoted_skill(&pool, company_id, "release-audit").await;
        let first = publish(
            &pool,
            company_id,
            &manifest("release-assurance", 1, skill_id, "release-audit", None),
        )
        .await;
        let second = publish(
            &pool,
            company_id,
            &manifest("release-assurance", 2, skill_id, "release-audit", None),
        )
        .await;

        for statement in [
            "UPDATE company_shared_package_versions SET name='rewritten' WHERE id=$1",
            "DELETE FROM company_shared_package_versions WHERE id=$1",
        ] {
            let error = sqlx::query(statement)
                .bind(first)
                .execute(&pool)
                .await
                .expect_err("package versions are append-only");
            assert_eq!(
                error
                    .as_database_error()
                    .and_then(|error| error.code())
                    .as_deref(),
                Some("23514"),
                "{statement}"
            );
        }

        install(&pool, company_id, first).await.unwrap();
        let second_enabled = install(&pool, company_id, second)
            .await
            .expect_err("only one enabled package per company");
        assert!(second_enabled
            .as_database_error()
            .is_some_and(|error| error.is_unique_violation()));

        let active = resolve_active_as_runtime(&pool, company_id)
            .await
            .unwrap()
            .expect("first package stays active");
        assert_eq!(active.package_id, first);
        assert_eq!(active.manifest.version, 1);

        // Exact-identity resolution is tenant scoped: another company cannot
        // replay this package even with its id.
        let mut tx = pool.begin().await.unwrap();
        let cross_tenant = resolve_package_for_execution_tx(&mut tx, other_company, first).await;
        assert_eq!(
            refusal_code(cross_tenant.map(Some)),
            "shared_package_missing"
        );
        tx.rollback().await.unwrap();

        // A catalog row whose stored hash does not match its manifest is refused
        // before any member check runs.
        let tampered = publish_with_hash(
            &pool,
            company_id,
            &manifest("tampered", 1, skill_id, "release-audit", None),
            &format!("sha256:{}", "f".repeat(64)),
        )
        .await;
        let mut tx = pool.begin().await.unwrap();
        let mismatch = resolve_package_for_execution_tx(&mut tx, company_id, tampered).await;
        assert_eq!(
            refusal_code(mismatch.map(Some)),
            "shared_package_manifest_hash_mismatch"
        );
        tx.rollback().await.unwrap();
    }
}
