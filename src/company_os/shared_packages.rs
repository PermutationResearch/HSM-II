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
pub(crate) struct SharedPackageManifest {
    pub schema: String,
    pub package_slug: String,
    pub name: String,
    pub description: String,
    pub version: i32,
    pub skill: SharedSkillRef,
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
            FOR SHARE OF p,b"#,
    )
    .bind(company_id)
    .fetch_optional(&mut **tx)
    .await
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
