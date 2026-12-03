//! Durable, company-scoped semantic Surface publication and readback.

use axum::{
    extract::{DefaultBodyLimit, Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::sse::{Event as SseEvent, KeepAlive, Sse},
    routing::get,
    Json, Router,
};
use chrono::{DateTime, Utc};
use hsm_api_contract::surface::{
    SurfaceDocument, SurfaceDraft, SurfaceInteraction, SurfaceInteractionType, SurfaceLifecycle,
    SurfaceProvenance, SurfaceProvenanceKind, MAX_SURFACE_REQUEST_BYTES,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{types::Json as SqlxJson, FromRow, PgPool, Postgres, Transaction};
use std::{convert::Infallible, time::Duration};
use uuid::Uuid;

use crate::console::ConsoleState;

mod openui;

type ApiError = (StatusCode, Json<Value>);
const SCOPE: &str = super::work_package_governance::SCOPE_TASKS;

pub(super) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/surfaces",
            get(list_surfaces).post(create_surface),
        )
        .route(
            "/api/company/companies/:company_id/surfaces/events",
            get(list_surface_events),
        )
        .route(
            "/api/company/companies/:company_id/surfaces/compact",
            axum::routing::post(compact_surface_events),
        )
        .route(
            "/api/company/companies/:company_id/surfaces/stream",
            get(stream_surface_events),
        )
        .route(
            "/api/company/companies/:company_id/surfaces/:surface_id",
            get(get_surface).put(update_surface),
        )
        .route(
            "/api/company/companies/:company_id/surfaces/:surface_id/events",
            axum::routing::post(post_surface_event),
        )
        .route(
            "/api/company/companies/:company_id/surfaces/:surface_id/input-state",
            get(get_surface_input_state),
        )
        .layer(DefaultBodyLimit::max(MAX_SURFACE_REQUEST_BYTES + 2_048))
        .route(
            "/api/company/companies/:company_id/openui",
            axum::routing::post(openui::handle).layer(DefaultBodyLimit::max(300 * 1024)),
        )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PublishSurfaceBody {
    idempotency_key: String,
    #[serde(default)]
    expected_revision: Option<i64>,
    content: SurfaceDraft,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SurfaceEventBody {
    idempotency_key: String,
    expected_revision: i64,
    #[serde(rename = "eventType")]
    event_type: SurfaceInteractionType,
    #[serde(rename = "nodeKey")]
    node_key: String,
    #[serde(default)]
    input: Option<String>,
}

impl SurfaceEventBody {
    fn interaction(&self) -> SurfaceInteraction {
        SurfaceInteraction {
            event_type: self.event_type,
            node_key: self.node_key.clone(),
            input: self.input.clone(),
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListQuery {
    run_id: Option<Uuid>,
    limit: Option<i64>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EventsQuery {
    after_cursor: Option<i64>,
    run_id: Option<Uuid>,
    limit: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CompactEventsBody {
    through_cursor: i64,
}

#[derive(FromRow)]
struct SurfaceRow {
    id: Uuid,
    company_id: Uuid,
    owner: String,
    revision: i64,
    lifecycle: String,
    provenance_kind: String,
    source_id: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    content: SqlxJson<SurfaceDraft>,
}

impl SurfaceRow {
    fn into_document(self) -> Result<SurfaceDocument, ApiError> {
        let lifecycle = match self.lifecycle.as_str() {
            "active" => SurfaceLifecycle::Active,
            "waiting" => SurfaceLifecycle::Waiting,
            "completed" => SurfaceLifecycle::Completed,
            "archived" => SurfaceLifecycle::Archived,
            _ => return Err(internal("invalid stored Surface lifecycle")),
        };
        let kind = match self.provenance_kind.as_str() {
            "agent" => SurfaceProvenanceKind::Agent,
            "runtime" => SurfaceProvenanceKind::Runtime,
            "extension" => SurfaceProvenanceKind::Extension,
            _ => return Err(internal("invalid stored Surface provenance")),
        };
        Ok(SurfaceDocument {
            id: self.id,
            company_id: self.company_id,
            owner: self.owner,
            revision: self.revision,
            lifecycle,
            provenance: SurfaceProvenance {
                kind,
                source_id: self.source_id,
            },
            created_at: self.created_at,
            updated_at: self.updated_at,
            content: self.content.0,
        })
    }
}

#[derive(FromRow)]
struct ReplayRow {
    request_sha256: String,
    response_document: SqlxJson<SurfaceDocument>,
}

const SURFACE_COLUMNS: &str = "id,company_id,owner,revision,lifecycle,provenance_kind,source_id,created_at,updated_at,content";

fn bad_request(message: impl Into<String>) -> ApiError {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({"error":message.into()})),
    )
}

fn conflict(message: impl Into<String>) -> ApiError {
    (StatusCode::CONFLICT, Json(json!({"error":message.into()})))
}

fn internal(message: impl Into<String>) -> ApiError {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({"error":message.into()})),
    )
}

fn db(error: sqlx::Error) -> ApiError {
    internal(error.to_string())
}

fn pool(state: &ConsoleState) -> Result<&PgPool, ApiError> {
    state.company_db.as_ref().ok_or_else(super::no_db)
}

fn validate_publish(body: &PublishSurfaceBody, creating: bool) -> Result<Uuid, ApiError> {
    if body.idempotency_key.trim().is_empty()
        || body.idempotency_key.len() > 128
        || body.idempotency_key.chars().any(char::is_control)
    {
        return Err(bad_request(
            "idempotencyKey must be 1–128 printable characters",
        ));
    }
    if creating != body.expected_revision.is_none() {
        return Err(bad_request(if creating {
            "expectedRevision must be omitted when creating"
        } else {
            "expectedRevision is required when updating"
        }));
    }
    body.content.validate().map_err(bad_request)?;
    body.content
        .run_id
        .ok_or_else(|| bad_request("v0 Surfaces must link to an existing run"))
}

fn publisher_kind(governance: &Value) -> Result<&'static str, ApiError> {
    match governance
        .pointer("/identity/actor_kind")
        .and_then(Value::as_str)
    {
        Some("registered_agent") => Ok("agent"),
        Some("agent_binding") => Ok("runtime"),
        _ => Err((
            StatusCode::FORBIDDEN,
            Json(
                json!({"error":"Surface publication requires a registered agent or runtime principal"}),
            ),
        )),
    }
}

fn request_digest(body: &PublishSurfaceBody, operation: &str) -> Result<String, ApiError> {
    let value = serde_json::to_vec(&json!({
        "operation":operation,
        "expectedRevision":body.expected_revision,
        "content":body.content,
    }))
    .map_err(|error| internal(error.to_string()))?;
    Ok(format!("{:x}", Sha256::digest(value)))
}

fn content_digest(content: &SurfaceDraft) -> Result<String, ApiError> {
    let value = serde_json::to_vec(content).map_err(|error| internal(error.to_string()))?;
    Ok(format!("{:x}", Sha256::digest(value)))
}

async fn admitted_tx<'a>(
    pool: &'a PgPool,
    company_id: Uuid,
    headers: &HeaderMap,
    admission: &super::http_api::VerifiedMutationAdmission,
) -> Result<(Transaction<'a, Postgres>, String, Value), ApiError> {
    admission.require_company(company_id)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(db)?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE).await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1::text, 731905))")
        .bind(company_id.to_string())
        .execute(&mut *tx)
        .await
        .map_err(db)?;
    let (actor, governance) =
        super::http_api::revalidate_mutation_admission_tx(&mut tx, headers, admission, SCOPE)
            .await?;
    Ok((tx, actor, governance))
}

async fn read_tx<'a>(
    pool: &'a PgPool,
    company_id: Uuid,
    headers: &HeaderMap,
) -> Result<Transaction<'a, Postgres>, ApiError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(db)?;
    super::http_ops::require_company_surface_read_principal_tx(&mut tx, company_id, headers)
        .await?;
    Ok(tx)
}

async fn run_task_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    draft: &SurfaceDraft,
    run_id: Uuid,
) -> Result<Option<Uuid>, ApiError> {
    let task_id: Option<Option<Uuid>> =
        sqlx::query_scalar("SELECT task_id FROM agent_runs_stored WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(run_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(db)?;
    let Some(task_id) = task_id else {
        return Err(bad_request("runId does not belong to this company"));
    };
    if draft.task_id.is_some() && draft.task_id != task_id {
        return Err(bad_request("taskId does not match the linked run"));
    }
    Ok(task_id)
}

fn collect_references<'a>(
    node: &'a hsm_api_contract::surface::SurfaceNode,
    out: &mut Vec<(&'a str, &'a str)>,
) {
    use hsm_api_contract::surface::SurfaceNode;
    match node {
        SurfaceNode::Stack { children, .. }
        | SurfaceNode::Row { children, .. }
        | SurfaceNode::Section { children, .. } => {
            for child in children {
                collect_references(child, out);
            }
        }
        SurfaceNode::ArtifactRef { artifact_id, .. } => out.push(("artifact", artifact_id)),
        SurfaceNode::ResourceRef { resource_id, .. } => out.push(("resource", resource_id)),
        SurfaceNode::ActionRef { action_id, .. } => out.push(("action", action_id)),
        _ => {}
    }
}

async fn validate_references_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    draft: &SurfaceDraft,
) -> Result<(), ApiError> {
    let run_id = draft
        .run_id
        .ok_or_else(|| bad_request("Surface runId is required"))?;
    let mut references = Vec::new();
    collect_references(&draft.tree, &mut references);
    for (kind, reference) in references {
        let (kind, raw_id) = if kind == "resource" {
            reference.split_once(':').ok_or_else(|| bad_request(
                "resourceRef must use a canonical task:<id>, run:<id>, artifact:<id>, or agent:<id> identity",
            ))?
        } else {
            (kind, reference)
        };
        let id = Uuid::parse_str(raw_id)
            .map_err(|_| bad_request("Surface reference identity must contain a UUID"))?;
        let exists: bool = match kind {
            "artifact" => sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM company_blob_artifacts WHERE company_id=$1 AND id=$2 AND (run_id IS NULL OR run_id=$3))",
            ).bind(company_id).bind(id).bind(run_id).fetch_one(&mut **tx).await.map_err(db)?,
            "action" => sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM company_approval_requests WHERE company_id=$1 AND id=$2)",
            ).bind(company_id).bind(id).fetch_one(&mut **tx).await.map_err(db)?,
            "task" => sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM tasks WHERE company_id=$1 AND id=$2)",
            ).bind(company_id).bind(id).fetch_one(&mut **tx).await.map_err(db)?,
            "run" => sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM agent_runs_stored WHERE company_id=$1 AND id=$2)",
            ).bind(company_id).bind(id).fetch_one(&mut **tx).await.map_err(db)?,
            "agent" => sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND id=$2)",
            ).bind(company_id).bind(id).fetch_one(&mut **tx).await.map_err(db)?,
            _ => return Err(bad_request("unsupported Company OS resourceRef kind")),
        };
        if !exists {
            return Err(bad_request(
                "Surface reference does not resolve in this company",
            ));
        }
    }
    Ok(())
}

pub(super) async fn replay_extension_surface_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    idempotency_key: &str,
    request_sha256: &str,
) -> Result<Option<SurfaceDocument>, String> {
    let previous = sqlx::query_as::<_, ReplayRow>(
        "SELECT request_sha256,response_document FROM company_surface_idempotency WHERE company_id=$1 AND actor=$2 AND idempotency_key=$3",
    )
    .bind(company_id)
    .bind(actor)
    .bind(idempotency_key)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| error.to_string())?;
    match previous {
        Some(row) if row.request_sha256 == request_sha256 => Ok(Some(row.response_document.0)),
        Some(_) => Err("idempotencyKey was used for a different extension Surface".into()),
        None => Ok(None),
    }
}

pub(super) async fn create_extension_surface_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    source_id: &str,
    run_id: Uuid,
    actor: &str,
    idempotency_key: &str,
    request_sha256: &str,
    content: &SurfaceDraft,
) -> Result<SurfaceDocument, String> {
    content.validate().map_err(|error| error.to_string())?;
    if content.run_id != Some(run_id) {
        return Err("extension Surface must link to its authenticated run".into());
    }
    if source_id.trim().is_empty() || source_id.len() > 256 {
        return Err("extension Surface source identity is invalid".into());
    }
    if idempotency_key.trim().is_empty()
        || idempotency_key.len() > 128
        || idempotency_key.chars().any(char::is_control)
    {
        return Err("extension Surface idempotencyKey is invalid".into());
    }
    let task_id = run_task_tx(tx, company_id, content, run_id)
        .await
        .map_err(|(_, body)| {
            body.0
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("extension Surface run is unavailable")
                .to_string()
        })?;
    validate_references_tx(tx, company_id, content)
        .await
        .map_err(|(_, body)| {
            body.0
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("extension Surface reference is invalid")
                .to_string()
        })?;
    let content_hash = content_digest(content).map_err(|(_, body)| {
        body.0
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("extension Surface digest failed")
            .to_string()
    })?;
    let id = Uuid::new_v4();
    let row = sqlx::query_as::<_, SurfaceRow>(&format!(
        "INSERT INTO company_surface_documents(id,company_id,run_id,task_id,owner,provenance_kind,source_id,content,content_sha256) \
         VALUES($1,$2,$3,$4,$5,'extension',$6,$7,$8) RETURNING {SURFACE_COLUMNS}"
    ))
    .bind(id)
    .bind(company_id)
    .bind(run_id)
    .bind(task_id)
    .bind(actor)
    .bind(source_id)
    .bind(SqlxJson(content))
    .bind(content_hash)
    .fetch_one(&mut **tx)
    .await
    .map_err(|error| error.to_string())?;
    let document = row.into_document().map_err(|(_, body)| {
        body.0
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("stored Surface is invalid")
            .to_string()
    })?;
    let cursor: i64 = sqlx::query_scalar(
        "INSERT INTO company_surface_events(company_id,surface_id,revision,event_type,actor,idempotency_key,request_sha256,content) \
         VALUES($1,$2,$3,'published',$4,$5,$6,$7) RETURNING cursor",
    )
    .bind(company_id)
    .bind(document.id)
    .bind(document.revision)
    .bind(actor)
    .bind(idempotency_key)
    .bind(request_sha256)
    .bind(SqlxJson(&document))
    .fetch_one(&mut **tx)
    .await
    .map_err(|error| error.to_string())?;
    sqlx::query(
        "INSERT INTO company_surface_idempotency(company_id,actor,idempotency_key,surface_id,cursor,event_type,request_sha256,response_document) \
         VALUES($1,$2,$3,$4,$5,'published',$6,$7)",
    )
    .bind(company_id)
    .bind(actor)
    .bind(idempotency_key)
    .bind(document.id)
    .bind(cursor)
    .bind(request_sha256)
    .bind(SqlxJson(&document))
    .execute(&mut **tx)
    .await
    .map_err(|error| error.to_string())?;
    Ok(document)
}

async fn replay_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    key: &str,
    digest: &str,
) -> Result<Option<SurfaceDocument>, ApiError> {
    let previous = sqlx::query_as::<_, ReplayRow>(
        "SELECT request_sha256,response_document FROM company_surface_idempotency WHERE company_id=$1 AND actor=$2 AND idempotency_key=$3",
    )
    .bind(company_id)
    .bind(actor)
    .bind(key)
    .fetch_optional(&mut **tx)
    .await
    .map_err(db)?;
    match previous {
        Some(row) if row.request_sha256 == digest => Ok(Some(row.response_document.0)),
        Some(_) => Err(conflict("idempotencyKey was used for a different request")),
        None => Ok(None),
    }
}

async fn create_surface(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<PublishSurfaceBody>,
) -> Result<(StatusCode, Json<SurfaceDocument>), ApiError> {
    let run_id = validate_publish(&body, true)?;
    let digest = request_digest(&body, "create")?;
    let content_hash = content_digest(&body.content)?;
    let (mut tx, actor, governance) =
        admitted_tx(pool(&state)?, company_id, &headers, &admission).await?;
    let provenance_kind = publisher_kind(&governance)?;
    if let Some(previous) =
        replay_tx(&mut tx, company_id, &actor, &body.idempotency_key, &digest).await?
    {
        tx.commit().await.map_err(db)?;
        return Ok((StatusCode::CREATED, Json(previous)));
    }
    let task_id = run_task_tx(&mut tx, company_id, &body.content, run_id).await?;
    validate_references_tx(&mut tx, company_id, &body.content).await?;
    let id = Uuid::new_v4();
    let row = sqlx::query_as::<_, SurfaceRow>(&format!(
        "INSERT INTO company_surface_documents(id,company_id,run_id,task_id,owner,provenance_kind,source_id,content,content_sha256) \
         VALUES($1,$2,$3,$4,$5,$6,$5,$7,$8) RETURNING {}",
        SURFACE_COLUMNS
    ))
    .bind(id).bind(company_id).bind(run_id).bind(task_id).bind(&actor)
    .bind(provenance_kind).bind(SqlxJson(&body.content)).bind(&content_hash)
    .fetch_one(&mut *tx).await.map_err(db)?;
    let document = row.into_document()?;
    append_event_tx(
        &mut tx,
        &document,
        &actor,
        &body.idempotency_key,
        &digest,
        &content_hash,
        &governance,
    )
    .await?;
    tx.commit().await.map_err(db)?;
    Ok((StatusCode::CREATED, Json(document)))
}

async fn update_surface(
    State(state): State<ConsoleState>,
    Path((company_id, surface_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<PublishSurfaceBody>,
) -> Result<Json<SurfaceDocument>, ApiError> {
    let run_id = validate_publish(&body, false)?;
    let digest = request_digest(&body, &format!("update:{surface_id}"))?;
    let content_hash = content_digest(&body.content)?;
    let (mut tx, actor, governance) =
        admitted_tx(pool(&state)?, company_id, &headers, &admission).await?;
    if let Some(previous) =
        replay_tx(&mut tx, company_id, &actor, &body.idempotency_key, &digest).await?
    {
        tx.commit().await.map_err(db)?;
        return Ok(Json(previous));
    }
    let prior: Option<(String, Uuid, i64)> = sqlx::query_as(
        "SELECT owner,run_id,revision FROM company_surface_documents WHERE company_id=$1 AND id=$2 FOR UPDATE",
    )
    .bind(company_id).bind(surface_id).fetch_optional(&mut *tx).await.map_err(db)?;
    let Some((owner, original_run, revision)) = prior else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"Surface not found"})),
        ));
    };
    if owner != actor {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error":"only the publisher may revise this Surface"})),
        ));
    }
    if original_run != run_id {
        return Err(bad_request("runId cannot change across revisions"));
    }
    if body.expected_revision != Some(revision) {
        return Err(conflict("stale Surface revision"));
    }
    let task_id = run_task_tx(&mut tx, company_id, &body.content, run_id).await?;
    validate_references_tx(&mut tx, company_id, &body.content).await?;
    let row = sqlx::query_as::<_, SurfaceRow>(
        "UPDATE company_surface_documents SET revision=revision+1,task_id=$3,content=$4,content_sha256=$5,updated_at=clock_timestamp() \
         WHERE company_id=$1 AND id=$2 AND revision=$6 \
         RETURNING id,company_id,owner,revision,lifecycle,provenance_kind,source_id,created_at,updated_at,content",
    )
    .bind(company_id).bind(surface_id).bind(task_id).bind(SqlxJson(&body.content))
    .bind(&content_hash).bind(revision)
    .fetch_one(&mut *tx).await.map_err(db)?;
    let document = row.into_document()?;
    append_event_tx(
        &mut tx,
        &document,
        &actor,
        &body.idempotency_key,
        &digest,
        &content_hash,
        &governance,
    )
    .await?;
    tx.commit().await.map_err(db)?;
    Ok(Json(document))
}

async fn post_surface_event(
    State(state): State<ConsoleState>,
    Path((company_id, surface_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<SurfaceEventBody>,
) -> Result<Json<Value>, ApiError> {
    if body.idempotency_key.trim().is_empty()
        || body.idempotency_key.len() > 128
        || body.idempotency_key.chars().any(char::is_control)
        || body.expected_revision < 1
    {
        return Err(bad_request("invalid idempotencyKey or expectedRevision"));
    }
    let interaction = body.interaction();
    let digest = format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&json!({
                "surfaceId":surface_id,
                "expectedRevision":body.expected_revision,
                "interaction":interaction,
            }))
            .map_err(|error| internal(error.to_string()))?
        )
    );
    let (mut tx, actor, governance) =
        admitted_tx(pool(&state)?, company_id, &headers, &admission).await?;
    let replay: Option<(i64, Uuid, String, String, Value)> = sqlx::query_as(
        "SELECT cursor,surface_id,event_type,request_sha256,response \
         FROM company_surface_idempotency WHERE company_id=$1 AND actor=$2 AND idempotency_key=$3",
    )
    .bind(company_id)
    .bind(&actor)
    .bind(&body.idempotency_key)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db)?;
    if let Some((_cursor, existing_surface, event_type, previous_digest, mut response)) = replay {
        if existing_surface != surface_id
            || event_type != interaction.event_type.as_str()
            || previous_digest != digest
        {
            return Err(conflict("idempotencyKey was used for a different request"));
        }
        response["replayed"] = json!(true);
        tx.commit().await.map_err(db)?;
        return Ok(Json(response));
    }
    let prior = sqlx::query_as::<_, SurfaceRow>(&format!(
        "SELECT {SURFACE_COLUMNS} FROM company_surface_documents WHERE company_id=$1 AND id=$2 FOR UPDATE"
    ))
    .bind(company_id).bind(surface_id).fetch_optional(&mut *tx).await.map_err(db)?
    .ok_or_else(|| (StatusCode::NOT_FOUND, Json(json!({"error":"Surface not found"}))))?
    .into_document()?;
    if prior.revision != body.expected_revision {
        return Err(conflict("stale Surface revision"));
    }
    if prior.lifecycle == SurfaceLifecycle::Archived {
        return Err(conflict("archived Surface does not accept events"));
    }
    interaction.validate(&prior.content).map_err(bad_request)?;
    if prior.content.kind == "openui_interactive"
        && matches!(
            interaction.event_type,
            SurfaceInteractionType::Change | SurfaceInteractionType::Submit
        )
    {
        openui::validate_interaction(&prior.content, &interaction).await?;
    }

    if matches!(
        interaction.event_type,
        SurfaceInteractionType::Change | SurfaceInteractionType::Submit
    ) {
        sqlx::query(
            "INSERT INTO company_surface_input_state(company_id,surface_id,actor,node_key,input) \
             VALUES($1,$2,$3,$4,$5) ON CONFLICT(company_id,surface_id,actor,node_key) \
             DO UPDATE SET input=EXCLUDED.input,updated_at=clock_timestamp()",
        )
        .bind(company_id)
        .bind(surface_id)
        .bind(&actor)
        .bind(&interaction.node_key)
        .bind(
            interaction
                .input
                .as_deref()
                .expect("validated input interaction"),
        )
        .execute(&mut *tx)
        .await
        .map_err(db)?;
    }
    let mut input_id = None;
    let mut thread_id = None;
    if interaction.event_type == SurfaceInteractionType::Submit {
        let run_id = prior
            .content
            .run_id
            .ok_or_else(|| conflict("Surface has no linked run"))?;
        let run: Option<(String, Value)> = sqlx::query_as(
            "SELECT external_system,meta FROM agent_runs_stored WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(run_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(db)?;
        let Some((system, meta)) = run else {
            return Err(conflict("linked run is unavailable"));
        };
        let resolved_thread_id = meta
            .get("thread_id")
            .and_then(Value::as_str)
            .and_then(|value| Uuid::parse_str(value).ok());
        if system != "operator-chat" || resolved_thread_id.is_none() {
            return Err(conflict("linked run has no durable AgentChat input seam"));
        }
        thread_id = resolved_thread_id;
        let outcome = super::agent_chat_queue::enqueue_tx(
            &mut tx,
            company_id,
            thread_id.expect("checked"),
            &actor,
            "user",
            interaction.input.as_deref().expect("validated"),
            &format!(
                "surface:{surface_id}:{:x}",
                Sha256::digest(body.idempotency_key.as_bytes())
            ),
        )
        .await
        .map_err(|error| (error.status(), Json(json!({"error":error.to_string()}))))?;
        input_id = Some(outcome.input_id);
    }
    let row = sqlx::query_as::<_, SurfaceRow>(&format!(
        "UPDATE company_surface_documents SET revision=revision+1,updated_at=clock_timestamp() \
         WHERE company_id=$1 AND id=$2 AND revision=$3 RETURNING {SURFACE_COLUMNS}"
    ))
    .bind(company_id)
    .bind(surface_id)
    .bind(prior.revision)
    .fetch_one(&mut *tx)
    .await
    .map_err(db)?;
    let document = row.into_document()?;
    let input_digest = interaction
        .input
        .as_deref()
        .map(|input| format!("{:x}", Sha256::digest(input.as_bytes())));
    let event_input = json!({
        "revision":document.revision,
        "nodeKey":interaction.node_key,
        "inputSha256":input_digest,
        "inputId":input_id,
        "threadId":thread_id,
    });
    let cursor: i64 = sqlx::query_scalar(
        "INSERT INTO company_surface_events(company_id,surface_id,revision,event_type,actor,idempotency_key,request_sha256,content,input) \
         VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9) RETURNING cursor",
    )
    .bind(company_id).bind(surface_id).bind(document.revision)
    .bind(interaction.event_type.as_str()).bind(&actor).bind(&body.idempotency_key)
    .bind(&digest).bind(SqlxJson(&document)).bind(SqlxJson(&event_input))
    .fetch_one(&mut *tx).await.map_err(db)?;
    let response = json!({
        "cursor":cursor,"surfaceId":surface_id,"revision":document.revision,
        "eventType":interaction.event_type.as_str(),"inputId":input_id,
        "threadId":thread_id,"replayed":false,
    });
    sqlx::query(
        "INSERT INTO company_surface_idempotency(company_id,actor,idempotency_key,surface_id,cursor,event_type,request_sha256,response) \
         VALUES($1,$2,$3,$4,$5,$6,$7,$8)",
    )
    .bind(company_id)
    .bind(&actor)
    .bind(&body.idempotency_key)
    .bind(surface_id)
    .bind(cursor)
    .bind(interaction.event_type.as_str())
    .bind(&digest)
    .bind(SqlxJson(&response))
    .execute(&mut *tx)
    .await
    .map_err(db)?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx, company_id, &actor, interaction.event_type.as_str(),
        "company_surface", &surface_id.to_string(),
        json!({"cursor":cursor,"revision":document.revision,"node_key":interaction.node_key,"input_id":input_id}),
        &governance,
    ).await?;
    tx.commit().await.map_err(db)?;
    Ok(Json(response))
}

async fn append_event_tx(
    tx: &mut Transaction<'_, Postgres>,
    document: &SurfaceDocument,
    actor: &str,
    key: &str,
    digest: &str,
    content_hash: &str,
    governance: &Value,
) -> Result<(), ApiError> {
    let cursor: i64 = sqlx::query_scalar(
        "INSERT INTO company_surface_events(company_id,surface_id,revision,event_type,actor,idempotency_key,request_sha256,content) \
         VALUES($1,$2,$3,'published',$4,$5,$6,$7) RETURNING cursor",
    )
    .bind(document.company_id).bind(document.id).bind(document.revision)
    .bind(actor).bind(key).bind(digest).bind(SqlxJson(document))
    .fetch_one(&mut **tx).await.map_err(db)?;
    sqlx::query(
        "INSERT INTO company_surface_idempotency(company_id,actor,idempotency_key,surface_id,cursor,event_type,request_sha256,response_document) \
         VALUES($1,$2,$3,$4,$5,'published',$6,$7)",
    )
    .bind(document.company_id)
    .bind(actor)
    .bind(key)
    .bind(document.id)
    .bind(cursor)
    .bind(digest)
    .bind(SqlxJson(document))
    .execute(&mut **tx)
    .await
    .map_err(db)?;
    super::tool_catalog::record_governed_receipt_tx(
        tx,
        document.company_id,
        actor,
        "surface_published",
        "company_surface",
        &document.id.to_string(),
        json!({
            "revision":document.revision,
            "run_id":document.content.run_id,
            "content_sha256":content_hash,
        }),
        governance,
    )
    .await?;
    Ok(())
}

async fn get_surface_input_state(
    State(state): State<ConsoleState>,
    Path((company_id, surface_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool(&state)?, company_id)
        .await
        .map_err(db)?;
    let actor =
        super::http_ops::require_company_surface_read_principal_tx(&mut tx, company_id, &headers)
            .await?;
    // Lock the projection so revision and state are a coherent readback.
    let revision: Option<i64> = sqlx::query_scalar(
        "SELECT revision FROM company_surface_documents WHERE company_id=$1 AND id=$2 FOR SHARE",
    )
    .bind(company_id)
    .bind(surface_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db)?;
    let revision = revision.ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({"error":"Surface not found"})),
        )
    })?;
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT node_key,input FROM company_surface_input_state \
         WHERE company_id=$1 AND surface_id=$2 AND actor=$3 ORDER BY node_key",
    )
    .bind(company_id)
    .bind(surface_id)
    .bind(actor)
    .fetch_all(&mut *tx)
    .await
    .map_err(db)?;
    let state: serde_json::Map<String, Value> = rows
        .into_iter()
        .map(|(key, value)| (key, Value::String(value)))
        .collect();
    tx.commit().await.map_err(db)?;
    Ok(Json(json!({"revision":revision,"state":state})))
}

async fn get_surface(
    State(state): State<ConsoleState>,
    Path((company_id, surface_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<Json<SurfaceDocument>, ApiError> {
    let mut tx = read_tx(pool(&state)?, company_id, &headers).await?;
    let row = sqlx::query_as::<_, SurfaceRow>(&format!(
        "SELECT {SURFACE_COLUMNS} FROM company_surface_documents WHERE company_id=$1 AND id=$2"
    ))
    .bind(company_id)
    .bind(surface_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db)?;
    tx.commit().await.map_err(db)?;
    row.ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({"error":"Surface not found"})),
        )
    })?
    .into_document()
    .map(Json)
}

async fn list_surfaces(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(query): Query<ListQuery>,
    headers: HeaderMap,
) -> Result<Json<Vec<SurfaceDocument>>, ApiError> {
    let limit = query.limit.unwrap_or(50);
    if !(1..=100).contains(&limit) {
        return Err(bad_request("limit must be 1–100"));
    }
    let mut tx = read_tx(pool(&state)?, company_id, &headers).await?;
    let rows = sqlx::query_as::<_, SurfaceRow>(&format!(
        "SELECT {SURFACE_COLUMNS} FROM company_surface_documents WHERE company_id=$1 AND ($2::uuid IS NULL OR run_id=$2) ORDER BY updated_at DESC,id DESC LIMIT $3"
    ))
    .bind(company_id).bind(query.run_id).bind(limit)
    .fetch_all(&mut *tx).await.map_err(db)?;
    tx.commit().await.map_err(db)?;
    rows.into_iter()
        .map(SurfaceRow::into_document)
        .collect::<Result<Vec<_>, _>>()
        .map(Json)
}

async fn list_surface_events(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(query): Query<EventsQuery>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let limit = query.limit.unwrap_or(100);
    let after = query.after_cursor.unwrap_or(0);
    if !(1..=500).contains(&limit) || after < 0 {
        return Err(bad_request("invalid Surface event cursor or limit"));
    }
    let mut tx = read_tx(pool(&state)?, company_id, &headers).await?;
    let compacted_through: i64 = sqlx::query_scalar(
        "SELECT COALESCE((SELECT compacted_through_cursor FROM company_surface_event_compaction_state WHERE company_id=$1),0)",
    )
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(db)?;
    let snapshot = if after < compacted_through {
        Some(load_surface_snapshot_tx(&mut tx, company_id, query.run_id).await?)
    } else {
        None
    };
    let replay_after = if snapshot.is_some() {
        compacted_through
    } else {
        after
    };
    let rows: Vec<(i64, Uuid, i64, String, String, DateTime<Utc>)> = sqlx::query_as(
        "SELECT cursor,surface_id,revision,event_type,actor,created_at \
         FROM company_surface_events WHERE company_id=$1 AND cursor>$2 \
           AND ($3::uuid IS NULL OR surface_id IN (SELECT id FROM company_surface_documents WHERE company_id=$1 AND run_id=$3)) \
         ORDER BY cursor LIMIT $4",
    )
    .bind(company_id)
    .bind(replay_after)
    .bind(query.run_id)
    .bind(limit)
    .fetch_all(&mut *tx)
    .await
    .map_err(db)?;
    tx.commit().await.map_err(db)?;
    let events: Vec<_> = rows
        .iter()
        .map(|(cursor, id, revision, kind, actor, at)| {
            json!({
                "cursor":cursor,"surfaceId":id,"revision":revision,
                "eventType":kind,"actor":actor,"createdAt":at,
            })
        })
        .collect();
    let next = rows.last().map(|row| row.0).unwrap_or(replay_after);
    Ok(Json(json!({
        "snapshot":snapshot.map(|documents| json!({"cursor":compacted_through,"documents":documents})),
        "events":events,
        "nextCursor":next,
    })))
}

async fn load_surface_snapshot_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Option<Uuid>,
) -> Result<Vec<SurfaceDocument>, ApiError> {
    let rows: Vec<(SqlxJson<SurfaceDocument>,)> = sqlx::query_as(
        "SELECT content FROM company_surface_snapshots WHERE company_id=$1 AND ($2::uuid IS NULL OR run_id=$2) ORDER BY surface_id",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(db)?;
    Ok(rows.into_iter().map(|(document,)| document.0).collect())
}

async fn compact_surface_events(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<CompactEventsBody>,
) -> Result<Json<Value>, ApiError> {
    if body.through_cursor < 1 {
        return Err(bad_request("throughCursor must be positive"));
    }
    let (mut tx, actor, governance) =
        admitted_tx(pool(&state)?, company_id, &headers, &admission).await?;
    let compacted_through: i64 =
        sqlx::query_scalar("SELECT public.company_surface_compact_events($1,$2)")
            .bind(company_id)
            .bind(body.through_cursor)
            .fetch_one(&mut *tx)
            .await
            .map_err(db)?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "surface_events_compacted",
        "company_surface_events",
        &company_id.to_string(),
        json!({"compacted_through_cursor":compacted_through}),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(db)?;
    Ok(Json(json!({"compactedThroughCursor":compacted_through})))
}

/// Revalidates the principal for every batch. A disconnected or revoked
/// subscriber cannot keep reading on the strength of its initial handshake.
async fn stream_surface_events(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(query): Query<EventsQuery>,
    headers: HeaderMap,
) -> Result<Sse<impl futures_util::Stream<Item = Result<SseEvent, Infallible>>>, ApiError> {
    let header_cursor = headers
        .get("last-event-id")
        .and_then(|value| value.to_str().ok())
        .map(str::parse::<i64>)
        .transpose()
        .map_err(|_| bad_request("invalid Last-Event-ID"))?;
    let mut after = header_cursor.or(query.after_cursor);
    if after.is_some_and(|value| value < 0) {
        return Err(bad_request("invalid Surface event cursor"));
    }
    let pool = pool(&state)?.clone();
    let mut initial = read_tx(&pool, company_id, &headers).await?;
    if after.is_none() {
        after = Some(
            sqlx::query_scalar(
                "SELECT COALESCE(MAX(cursor),0) FROM company_surface_events WHERE company_id=$1",
            )
            .bind(company_id)
            .fetch_one(&mut *initial)
            .await
            .map_err(db)?,
        );
    }
    initial.commit().await.map_err(db)?;
    let stream = async_stream::stream! {
        let mut cursor = after.unwrap_or(0);
        loop {
            let mut tx = match read_tx(&pool, company_id, &headers).await {
                Ok(tx) => tx,
                Err((status, _)) => {
                    let event = if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
                        "access_revoked"
                    } else {
                        "subscription_unavailable"
                    };
                    yield Ok(SseEvent::default().event(event)
                        .data("Surface subscription ended"));
                    break;
                }
            };
            let compacted_through: Result<i64, _> = sqlx::query_scalar(
                "SELECT COALESCE((SELECT compacted_through_cursor FROM company_surface_event_compaction_state WHERE company_id=$1),0)",
            )
            .bind(company_id)
            .fetch_one(&mut *tx)
            .await;
            let compacted_through = match compacted_through {
                Ok(value) => value,
                Err(_) => {
                    let _ = tx.rollback().await;
                    yield Ok(SseEvent::default().event("read_error")
                        .data("Surface subscription read failed"));
                    break;
                }
            };
            if cursor < compacted_through {
                let snapshots = match load_surface_snapshot_tx(&mut tx, company_id, query.run_id).await {
                    Ok(documents) => documents,
                    Err(_) => {
                        let _ = tx.rollback().await;
                        yield Ok(SseEvent::default().event("read_error")
                            .data("Surface snapshot recovery failed"));
                        break;
                    }
                };
                if tx.commit().await.is_err() {
                    yield Ok(SseEvent::default().event("read_error")
                        .data("Surface snapshot recovery failed"));
                    break;
                }
                cursor = compacted_through;
                let payload = json!({"cursor":cursor,"documents":snapshots});
                yield Ok(SseEvent::default().id(cursor.to_string()).event("surface_snapshot")
                    .data(payload.to_string()));
                continue;
            }
            let rows: Result<Vec<(i64, Uuid, i64, String, String, DateTime<Utc>)>, _> = sqlx::query_as(
                "SELECT cursor,surface_id,revision,event_type,actor,created_at \
                 FROM company_surface_events WHERE company_id=$1 AND cursor>$2 \
                   AND ($3::uuid IS NULL OR surface_id IN (SELECT id FROM company_surface_documents WHERE company_id=$1 AND run_id=$3)) \
                 ORDER BY cursor LIMIT 100",
            )
            .bind(company_id).bind(cursor).bind(query.run_id).fetch_all(&mut *tx).await;
            let rows = match rows {
                Ok(rows) => {
                    if tx.commit().await.is_err() {
                        yield Ok(SseEvent::default().event("read_error")
                            .data("Surface subscription read failed"));
                        break;
                    }
                    rows
                }
                Err(_) => {
                    let _ = tx.rollback().await;
                    yield Ok(SseEvent::default().event("read_error")
                        .data("Surface subscription read failed"));
                    break;
                }
            };
            let full = rows.len() == 100;
            for (next, surface_id, revision, event_type, actor, created_at) in rows {
                cursor = next;
                let payload = json!({
                    "cursor":next,"surfaceId":surface_id,"revision":revision,
                    "eventType":event_type,"actor":actor,"createdAt":created_at,
                });
                yield Ok(SseEvent::default().id(next.to_string()).event("surface_event")
                    .data(payload.to_string()));
            }
            if !full {
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    };
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}
