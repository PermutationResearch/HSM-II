//! Tenant-scoped read projection for the canonical extension trust registry.
//!
//! Signing and immutable package admission use [`super::extension_trust`]. This
//! module exposes versioned read projections plus governed capability and
//! lifecycle transitions for operators and extension-aware clients.

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use hsm_api_contract::extension::{
    EXTENSION_CONTRACT_VERSION, EXTENSION_NEGOTIATION_SCHEMA, ExtensionFeatureSet,
    ExtensionManifest, ExtensionNegotiationRequest, ExtensionNegotiationResponse,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{db_err, no_db, verify_company};

pub const EXTENSION_REGISTRY_SCHEMA: &str = "hsm.company_os.extension_registry.v1";
pub const EXTENSION_NEGOTIATION_ENDPOINT_SCHEMA: &str = "hsm.company_os.extension_negotiation.v1";
pub const EXTENSION_LIFECYCLE_SCHEMA: &str = "hsm.company_os.extension_lifecycle.v1";

pub(crate) async fn authorize_registry_read(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    headers: &HeaderMap,
) -> Result<(), (StatusCode, Json<Value>)> {
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_err("extension_registry.auth", error))?;
    super::work_package_governance::resolve_principal_read_only_tx(
        &mut tx,
        company_id,
        headers,
        "",
        "extension_registry_read",
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| db_err("extension_registry.auth.commit", error))?;
    Ok(())
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/extensions",
            get(list_extensions),
        )
        .route(
            "/api/company/companies/:company_id/extensions/:extension_id",
            get(get_extension),
        )
        .route(
            "/api/company/companies/:company_id/extensions/:extension_id/negotiate",
            post(negotiate_extension),
        )
        .route(
            "/api/company/companies/:company_id/extensions/:extension_id/lifecycle",
            post(transition_extension_lifecycle),
        )
        .route(
            "/api/company/companies/:company_id/extensions/:extension_id/capabilities",
            post(replace_extension_capabilities),
        )
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExtensionLifecycleBody {
    version: String,
    action: String,
    expected_generation_epoch: i64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExtensionCapabilitiesBody {
    version: String,
    grants: Vec<String>,
    expected_generation_epoch: i64,
}

/// Replace the explicit capability grant set for a reviewed extension.
/// Every grant must be requested by the immutable signed manifest. The row
/// lock, generation fence, and governance receipt make this an attributable
/// authority change rather than a convenience update.
async fn replace_extension_capabilities(
    State(st): State<ConsoleState>,
    Path((company_id, extension_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Json(body): Json<ExtensionCapabilitiesBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;

    let version = body.version.trim();
    if version.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "version required" })),
        ));
    }
    if body.grants.len() > 128 {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "at most 128 capability grants may be set" })),
        ));
    }
    let mut grants = Vec::with_capacity(body.grants.len());
    for grant in &body.grants {
        if grant.trim() != grant.as_str()
            || grant.is_empty()
            || grant.len() > 256
            || grant.bytes().any(|byte| byte.is_ascii_control())
        {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "grants must be bounded non-control capability ids" })),
            ));
        }
        if grants.contains(grant) {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "grants must not contain duplicates" })),
            ));
        }
        grants.push(grant.clone());
    }

    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_err("extension_registry.capabilities.begin", error))?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, "company_os:extensions")
        .await?;
    let (actor, governance) = super::tool_catalog::require_governed_principal_tx(
        &mut tx,
        company_id,
        &headers,
        "company_os:extensions",
    )
    .await?;

    let row: Option<(Uuid, String, i64, SqlxJson<Value>)> = sqlx::query_as(
        "SELECT id,status,generation_epoch,requested_capabilities
         FROM company_extensions
         WHERE company_id=$1 AND extension_id=$2 AND version=$3
         FOR UPDATE",
    )
    .bind(company_id)
    .bind(&extension_id)
    .bind(version)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| db_err("extension_registry.capabilities.lookup", error))?;
    let Some((row_id, status, current_epoch, requested)) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "extension version not found" })),
        ));
    };
    if current_epoch != body.expected_generation_epoch {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": "stale extension generation",
                "expected": body.expected_generation_epoch,
                "actual": current_epoch,
            })),
        ));
    }
    if status != "reviewed" {
        return Err((
            StatusCode::CONFLICT,
            Json(
                json!({ "error": "capabilities may be granted only after review and before enable" }),
            ),
        ));
    }
    let requested = requested
        .0
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect::<Vec<_>>();
    if let Some(unrequested) = grants
        .iter()
        .find(|grant| !requested.iter().any(|requested| requested == *grant))
    {
        return Err((
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(
                json!({ "error": format!("capability `{unrequested}` is not requested by the signed manifest") }),
            ),
        ));
    }

    let (granted, generation_epoch): (SqlxJson<Value>, i64) = sqlx::query_as(
        "UPDATE company_extensions
         SET granted_capabilities=$3,generation_epoch=generation_epoch+1,updated_at=now()
         WHERE id=$1 AND company_id=$2
         RETURNING granted_capabilities,generation_epoch",
    )
    .bind(row_id)
    .bind(company_id)
    .bind(SqlxJson(json!(grants)))
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| db_err("extension_registry.capabilities.update", error))?;
    let receipt = super::tool_catalog::record_governed_receipt_returning_id_tx(
        &mut tx,
        company_id,
        &actor,
        "extension_capabilities_replaced",
        "company_extension",
        &row_id.to_string(),
        json!({
            "extensionId": extension_id,
            "version": version,
            "requestedCapabilities": requested,
            "grantedCapabilities": granted.0,
            "previousGenerationEpoch": current_epoch,
            "generationEpoch": generation_epoch,
        }),
        &governance,
    )
    .await?;
    let extension = super::extension_trust::get_registry_entry_tx(&mut tx, company_id, row_id)
        .await
        .map_err(|error| db_err("extension_registry.capabilities.projection", error))?;
    tx.commit()
        .await
        .map_err(|error| db_err("extension_registry.capabilities.commit", error))?;
    Ok(Json(json!({
        "schema": EXTENSION_LIFECYCLE_SCHEMA,
        "companyId": company_id,
        "extension": extension,
        "receiptId": receipt,
    })))
}

async fn transition_extension_lifecycle(
    State(st): State<ConsoleState>,
    Path((company_id, extension_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Json(body): Json<ExtensionLifecycleBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;

    let version = body.version.trim();
    if version.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "version required" })),
        ));
    }
    let action = body.action.trim().to_ascii_lowercase();
    let to_status = match action.as_str() {
        "review" => Some("reviewed"),
        "enable" => Some("trusted"),
        "quarantine" => Some("quarantined"),
        "disable" => Some("disabled"),
        "remove" => Some("revoked"),
        // Reload is a governed generation invalidation request. A separate
        // host executor may later acknowledge the actual process reload; this
        // endpoint never claims that a runtime was reloaded by itself.
        "reload" => None,
        _ => {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": "action must be review|enable|quarantine|disable|remove|reload"
                })),
            ));
        }
    };

    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_err("extension_registry.lifecycle", error))?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, "company_os:extensions")
        .await?;
    let (actor, governance) = super::tool_catalog::require_governed_principal_tx(
        &mut tx,
        company_id,
        &headers,
        "company_os:extensions",
    )
    .await?;

    let row: Option<(Uuid, String, i64)> = sqlx::query_as(
        "SELECT id,status,generation_epoch FROM company_extensions
         WHERE company_id = $1 AND extension_id = $2 AND version = $3
         FOR UPDATE",
    )
    .bind(company_id)
    .bind(&extension_id)
    .bind(version)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| db_err("extension_registry.lifecycle.lookup", error))?;
    let Some((row_id, current_status, current_epoch)) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "extension version not found" })),
        ));
    };

    if current_epoch != body.expected_generation_epoch {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": "stale extension generation",
                "expected": body.expected_generation_epoch,
                "actual": current_epoch,
            })),
        ));
    }

    if action == "enable" {
        let manifest: SqlxJson<Value> = sqlx::query_scalar(
            "SELECT manifest FROM company_extensions WHERE id=$1 AND company_id=$2",
        )
        .bind(row_id)
        .bind(company_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| db_err("extension_registry.enable.dependencies", error))?;
        if manifest.0.get("apiVersion").is_some() {
            let parsed: ExtensionManifest =
                serde_json::from_value(manifest.0).map_err(|error| {
                    db_err(
                        "extension_registry.enable.manifest",
                        sqlx::Error::Protocol(format!("stored manifest is invalid: {error}")),
                    )
                })?;
            let mut missing = Vec::new();
            for dependency in parsed.spec.dependencies {
                let versions: Vec<String> = sqlx::query_scalar(
                    "SELECT version FROM company_extensions
                     WHERE company_id=$1 AND extension_id=$2 AND status IN ('reviewed','trusted')",
                )
                .bind(company_id)
                .bind(&dependency.id)
                .fetch_all(&mut *tx)
                .await
                .map_err(|error| db_err("extension_registry.enable.dependencies.lookup", error))?;
                if !versions.iter().any(|version| {
                    super::extension_platform::dependency_version_satisfies(
                        version,
                        dependency.version_constraint.as_deref(),
                    )
                }) {
                    missing.push(json!({
                        "id": dependency.id,
                        "versionConstraint": dependency.version_constraint,
                        "availableVersions": versions,
                    }));
                }
            }
            if !missing.is_empty() {
                return Err((
                    StatusCode::CONFLICT,
                    Json(json!({
                        "error": "extension_dependencies_unsatisfied",
                        "dependencies": missing,
                    })),
                ));
            }
        }
    }

    if action == "reload" {
        if !matches!(current_status.as_str(), "reviewed" | "trusted") {
            return Err((
                StatusCode::FORBIDDEN,
                Json(json!({"error":"only reviewed or trusted extensions may be reloaded"})),
            ));
        }
        let link: Option<(Uuid, String)> = sqlx::query_as(
            "SELECT link_id,source_digest FROM company_extension_dev_links
             WHERE company_id=$1 AND extension_row_id=$2 AND hot_reload=true
               AND status IN ('linked','reloaded')
             ORDER BY updated_at DESC LIMIT 1 FOR UPDATE",
        )
        .bind(company_id)
        .bind(row_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| db_err("extension_registry.reload.lookup", error))?;
        let Some((link_id, source_digest)) = link else {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({"error":"reload requires an enabled hot_reload development link"})),
            ));
        };
        let next_epoch: i64 = sqlx::query_scalar(
            "UPDATE company_extensions SET generation_epoch=generation_epoch+1, updated_at=now()
             WHERE id=$1 AND company_id=$2 RETURNING generation_epoch",
        )
        .bind(row_id)
        .bind(company_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| db_err("extension_registry.reload.generation", error))?;
        let receipt = super::tool_catalog::record_governed_receipt_returning_id_tx(
            &mut tx,
            company_id,
            &actor,
            "extension_reload_requested",
            "company_extension_dev_link",
            &link_id.to_string(),
            json!({
                "extensionId": extension_id,
                "version": version,
                "linkId": link_id,
                "sourceDigest": source_digest,
                "previousGenerationEpoch": current_epoch,
                "generationEpoch": next_epoch,
                "runtimeStatus": "pending_host_executor",
                "runtimeReloadAttested": false,
                "hostExecutorRequired": true,
            }),
            &governance,
        )
        .await?;
        let extension = super::extension_trust::get_registry_entry_tx(&mut tx, company_id, row_id)
            .await
            .map_err(|error| db_err("extension_registry.reload.projection", error))?;
        tx.commit()
            .await
            .map_err(|error| db_err("extension_registry.reload.commit", error))?;
        return Ok(Json(json!({
            "schema": EXTENSION_LIFECYCLE_SCHEMA,
            "companyId": company_id,
            "extension": extension,
            "reload": {
                "accepted": true,
                "status": "pending_host_executor",
                "runtimeReloadAttested": false,
                "hostExecutorRequired": true,
                "generationEpoch": next_epoch,
                "receiptId": receipt,
            },
        })));
    }

    let transitioned = super::extension_trust::transition_extension_tx(
        &mut tx,
        company_id,
        row_id,
        to_status.expect("non-reload lifecycle action has a target status"),
        (action == "enable").then_some(actor.as_str()),
        Some(body.expected_generation_epoch),
    )
    .await
    .map_err(lifecycle_error)?;

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "extension_lifecycle_transitioned",
        "company_extension",
        &transitioned.id.to_string(),
        json!({
            "extensionId": transitioned.extension_id,
            "version": transitioned.version,
            "action": action,
            "status": transitioned.status,
            "generationEpoch": transitioned.generation_epoch,
        }),
        &governance,
    )
    .await?;

    let extension = super::extension_trust::get_registry_entry_tx(&mut tx, company_id, row_id)
        .await
        .map_err(|error| db_err("extension_registry.lifecycle.projection", error))?;

    tx.commit()
        .await
        .map_err(|error| db_err("extension_registry.lifecycle.commit", error))?;
    Ok(Json(json!({
        "schema": EXTENSION_LIFECYCLE_SCHEMA,
        "companyId": company_id,
        "extension": extension,
    })))
}

fn lifecycle_error(
    error: super::extension_trust::ExtensionTrustError,
) -> (StatusCode, Json<Value>) {
    use super::extension_trust::ExtensionTrustError;
    match error {
        ExtensionTrustError::Db(sqlx::Error::RowNotFound) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "extension version not found" })),
        ),
        error @ (ExtensionTrustError::InvalidTransition { .. }
        | ExtensionTrustError::StaleGeneration { .. }) => (
            StatusCode::CONFLICT,
            Json(json!({ "error": error.to_string() })),
        ),
        error => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        ),
    }
}

#[derive(Debug, Deserialize)]
struct ListQuery {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    extension_id: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
}

async fn list_extensions(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Query(query): Query<ListQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    authorize_registry_read(pool, company_id, &headers).await?;
    let extensions = super::extension_trust::list_registry(
        pool,
        company_id,
        query.status.as_deref(),
        query.extension_id.as_deref(),
        query.limit.unwrap_or(100),
    )
    .await
    .map_err(|error| db_err("extension_registry.list", error))?;
    let count = extensions.len();
    Ok(Json(json!({
        "schema": EXTENSION_REGISTRY_SCHEMA,
        "companyId": company_id,
        "extensions": extensions,
        "count": count,
    })))
}

async fn get_extension(
    State(st): State<ConsoleState>,
    Path((company_id, extension_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Query(query): Query<VersionQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    authorize_registry_read(pool, company_id, &headers).await?;
    let Some(extension) = super::extension_trust::get_registry_entry(
        pool,
        company_id,
        &extension_id,
        query.version.as_deref(),
    )
    .await
    .map_err(|error| db_err("extension_registry.get", error))?
    else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "extension version not found" })),
        ));
    };
    Ok(Json(json!({
        "schema": EXTENSION_REGISTRY_SCHEMA,
        "extension": extension,
    })))
}

/// Negotiate the transport-neutral extension contract against the immutable
/// manifest stored in the canonical trust registry. This endpoint is
/// deliberately read-only: a successful negotiation does not grant trust,
/// capabilities, or a run token.
async fn negotiate_extension(
    State(st): State<ConsoleState>,
    Path((company_id, extension_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Query(query): Query<VersionQuery>,
    Json(request): Json<ExtensionNegotiationRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    authorize_registry_read(pool, company_id, &headers).await?;
    let Some(extension) = super::extension_trust::get_registry_entry(
        pool,
        company_id,
        &extension_id,
        query.version.as_deref(),
    )
    .await
    .map_err(|error| db_err("extension_registry.negotiate", error))?
    else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "extension version not found" })),
        ));
    };

    let response = match serde_json::from_value::<ExtensionManifest>(extension.manifest.clone()) {
        Ok(manifest) => manifest.negotiate(&request),
        Err(error) => rejected_negotiation(
            &extension.extension_id,
            &extension.version,
            format!("stored manifest cannot be negotiated: {error}"),
        ),
    };
    Ok(Json(json!({
        "schema": EXTENSION_NEGOTIATION_ENDPOINT_SCHEMA,
        "companyId": company_id,
        "extensionId": extension.extension_id,
        "extensionVersion": extension.version,
        "manifestHash": extension.manifest_hash,
        "negotiation": response,
    })))
}

fn rejected_negotiation(
    extension_id: &str,
    extension_version: &str,
    reason: String,
) -> ExtensionNegotiationResponse {
    ExtensionNegotiationResponse {
        schema: EXTENSION_NEGOTIATION_SCHEMA.into(),
        extension_id: extension_id.into(),
        extension_version: extension_version.into(),
        protocol_version: EXTENSION_CONTRACT_VERSION.into(),
        accepted: false,
        capabilities: Vec::new(),
        features: ExtensionFeatureSet::default(),
        rejection_reason: Some(reason),
    }
}

#[derive(Debug, Deserialize)]
struct VersionQuery {
    #[serde(default)]
    version: Option<String>,
}
