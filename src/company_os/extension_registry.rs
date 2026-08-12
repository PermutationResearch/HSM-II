//! Tenant-scoped read projection for the canonical extension trust registry.
//!
//! Installation, signing, review, grants, and lifecycle transitions remain in
//! [`super::extension_trust`]. This module only exposes a stable versioned
//! read surface for operators and extension-aware clients.

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use hsm_api_contract::extension::{
    ExtensionFeatureSet, ExtensionManifest, ExtensionNegotiationRequest,
    ExtensionNegotiationResponse, EXTENSION_CONTRACT_VERSION, EXTENSION_NEGOTIATION_SCHEMA,
};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{db_err, no_db, verify_company};

pub const EXTENSION_REGISTRY_SCHEMA: &str = "hsm.company_os.extension_registry.v1";
pub const EXTENSION_NEGOTIATION_ENDPOINT_SCHEMA: &str = "hsm.company_os.extension_negotiation.v1";

async fn authorize_registry_read(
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
