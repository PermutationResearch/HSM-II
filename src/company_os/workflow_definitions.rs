//! Immutable, tenant-scoped workflow definition catalog.
//!
//! This module persists validated authoring artifacts only. It deliberately has
//! no scheduler, worker, provider, task-settlement, or approval authority.

use axum::{
    Json, Router,
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use company_os_core::workflow_definition::{WorkflowTreePreview, compile_workflow_markdown};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Postgres, Transaction, types::Json as SqlxJson};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{no_db, verify_company};

const CATALOG_SCHEMA: &str = "hsm.company_os.workflow_definition_catalog.v1";
const MUTATION_SCOPE: &str = super::work_package_governance::SCOPE_POLICY;

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/workflow-definitions",
            get(list_definitions),
        )
        .route(
            "/api/company/companies/:company_id/workflow-definitions/import",
            post(import_definition),
        )
        .route(
            "/api/company/companies/:company_id/workflow-definitions/:definition_id",
            get(get_definition),
        )
        .route(
            "/api/company/companies/:company_id/workflow-definitions/:definition_id/archive",
            post(archive_definition),
        )
        .route(
            "/api/company/companies/:company_id/workflow-definitions/:definition_id/versions/:version",
            get(get_definition_version),
        )
        .route(
            "/api/company/companies/:company_id/workflow-definitions/:definition_id/versions/:left_version/diff/:right_version",
            get(diff_definition_versions),
        )
        .route(
            "/api/company/companies/:company_id/workflow-definitions/:definition_id/versions/:version_id/promotion-events",
            post(record_promotion_event),
        )
        .route(
            "/api/company/companies/:company_id/workflow-definitions/:definition_id/versions/:version_id/tasks/:task_id",
            post(link_definition_to_task),
        )
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ImportDefinitionBody {
    slug: String,
    source: String,
    #[serde(default)]
    predecessor_version_id: Option<Uuid>,
    #[serde(default)]
    provenance: Map<String, Value>,
}

#[derive(Debug, Deserialize)]
struct ListDefinitionsQuery {
    #[serde(default)]
    include_archived: bool,
    #[serde(default)]
    limit: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PromotionEventBody {
    status: String,
    #[serde(default)]
    evidence: Map<String, Value>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LinkTaskBody {
    #[serde(default = "default_true")]
    required: bool,
}

fn default_true() -> bool {
    true
}

struct PreparedDefinition {
    version: i32,
    definition: Value,
    definition_hash: String,
    source_hash: String,
    tree: WorkflowTreePreview,
}

#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub(crate) struct WorkflowDefinitionExecutionRef {
    pub(crate) workflow_definition_id: Uuid,
    pub(crate) workflow_definition_version_id: Uuid,
    pub(crate) slug: String,
    pub(crate) version: i32,
    pub(crate) content_hash: String,
    pub(crate) required: bool,
}

#[derive(Debug)]
struct WorkflowDefinitionRefClaim {
    workflow_definition_id: Uuid,
    workflow_definition_version_id: Uuid,
    slug: String,
    version: i32,
    content_hash: String,
    required: bool,
}

fn workflow_definition_ref_claims(
    refs: &Value,
) -> Result<Vec<WorkflowDefinitionRefClaim>, sqlx::Error> {
    let mut claims = Vec::new();
    for value in refs.as_array().into_iter().flatten() {
        let Some(object) = value.as_object() else {
            continue;
        };
        if object.get("kind").and_then(Value::as_str) != Some("workflow_definition") {
            continue;
        }
        let malformed = || {
            sqlx::Error::Protocol(
                "workflow definition capability ref must contain exact definition/version identity"
                    .into(),
            )
        };
        let claim = WorkflowDefinitionRefClaim {
            workflow_definition_id: object
                .get("workflow_definition_id")
                .and_then(Value::as_str)
                .and_then(|value| Uuid::parse_str(value).ok())
                .ok_or_else(malformed)?,
            workflow_definition_version_id: object
                .get("workflow_definition_version_id")
                .and_then(Value::as_str)
                .and_then(|value| Uuid::parse_str(value).ok())
                .ok_or_else(malformed)?,
            slug: object
                .get("ref")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(malformed)?
                .to_owned(),
            version: object
                .get("version")
                .and_then(Value::as_i64)
                .and_then(|value| i32::try_from(value).ok())
                .filter(|value| *value > 0)
                .ok_or_else(malformed)?,
            content_hash: object
                .get("content_hash")
                .and_then(Value::as_str)
                .filter(|value| {
                    value.len() == 71
                        && value.starts_with("sha256:")
                        && value[7..]
                            .bytes()
                            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
                })
                .ok_or_else(malformed)?
                .to_owned(),
            required: object
                .get("required")
                .and_then(Value::as_bool)
                .unwrap_or(true),
        };
        claims.push(claim);
    }
    Ok(claims)
}

pub(crate) async fn resolve_execution_refs_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    refs: &Value,
) -> Result<Vec<WorkflowDefinitionExecutionRef>, sqlx::Error> {
    let claims = workflow_definition_ref_claims(refs)?;
    let mut resolved = std::collections::BTreeMap::new();
    for claim in claims {
        let exact = sqlx::query_as::<_, (String, i32, String)>(
            r#"SELECT d.slug,v.version,v.definition_hash
               FROM company_workflow_definitions d
               JOIN company_workflow_definition_versions v
                 ON v.company_id=d.company_id AND v.definition_id=d.id
               WHERE d.company_id=$1 AND d.id=$2 AND v.id=$3"#,
        )
        .bind(company_id)
        .bind(claim.workflow_definition_id)
        .bind(claim.workflow_definition_version_id)
        .fetch_optional(&mut **tx)
        .await?;
        let Some((slug, version, content_hash)) = exact else {
            return Err(sqlx::Error::Protocol(
                "workflow definition capability ref does not resolve in this company".into(),
            ));
        };
        if slug != claim.slug || version != claim.version || content_hash != claim.content_hash {
            return Err(sqlx::Error::Protocol(
                "workflow definition capability ref does not match immutable catalog content"
                    .into(),
            ));
        }
        let exact = WorkflowDefinitionExecutionRef {
            workflow_definition_id: claim.workflow_definition_id,
            workflow_definition_version_id: claim.workflow_definition_version_id,
            slug,
            version,
            content_hash,
            required: claim.required,
        };
        if resolved
            .insert(claim.workflow_definition_version_id, exact.clone())
            .is_some_and(|previous| previous != exact)
        {
            return Err(sqlx::Error::Protocol(
                "conflicting workflow definition capability refs target the same version".into(),
            ));
        }
    }
    Ok(resolved.into_values().collect())
}

pub(crate) async fn resolve_execution_refs(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    refs: &Value,
) -> Result<Vec<WorkflowDefinitionExecutionRef>, sqlx::Error> {
    if !refs
        .as_array()
        .into_iter()
        .flatten()
        .any(|value| value.get("kind").and_then(Value::as_str) == Some("workflow_definition"))
    {
        return Ok(Vec::new());
    }
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let resolved = resolve_execution_refs_tx(&mut tx, company_id, refs).await?;
    tx.commit().await?;
    Ok(resolved)
}

fn prepare_definition(source: &str) -> Result<PreparedDefinition, (StatusCode, Json<Value>)> {
    let compiled = compile_workflow_markdown(source).map_err(|diagnostics| {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({
                "schema": "hsm.company_os.workflow_definition.validation.v1",
                "valid": false,
                "diagnostics": diagnostics,
            })),
        )
    })?;
    let version = i32::try_from(compiled.definition().version()).map_err(|_| {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"error": "workflow version exceeds the persistence range"})),
        )
    })?;
    let definition = serde_json::to_value(compiled.definition())
        .expect("validated workflow definitions serialize");
    Ok(PreparedDefinition {
        version,
        tree: WorkflowTreePreview::from_definition(compiled.definition()),
        definition,
        definition_hash: compiled.content_hash().to_owned(),
        source_hash: sha256_prefixed(source.as_bytes()),
    })
}

fn sha256_prefixed(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    format!("sha256:{digest:x}")
}

fn valid_slug(slug: &str) -> bool {
    let bytes = slug.as_bytes();
    (1..=128).contains(&bytes.len())
        && bytes.first().is_some_and(u8::is_ascii_lowercase_or_digit)
        && bytes.last().is_some_and(u8::is_ascii_lowercase_or_digit)
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
}

trait AsciiSlugByte {
    fn is_ascii_lowercase_or_digit(&self) -> bool;
}

impl AsciiSlugByte for u8 {
    fn is_ascii_lowercase_or_digit(&self) -> bool {
        self.is_ascii_lowercase() || self.is_ascii_digit()
    }
}

async fn set_tenant_context(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<(), (StatusCode, Json<Value>)> {
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut **tx)
        .await
        .map_err(internal)?;
    Ok(())
}

async fn begin_read(
    state: &ConsoleState,
    company_id: Uuid,
) -> Result<Transaction<'_, Postgres>, (StatusCode, Json<Value>)> {
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    verify_company(pool, company_id).await?;
    let mut tx = pool.begin().await.map_err(internal)?;
    set_tenant_context(&mut tx, company_id).await?;
    Ok(tx)
}

async fn begin_write<'a>(
    state: &'a ConsoleState,
    headers: &HeaderMap,
    admission: &super::http_api::VerifiedMutationAdmission,
    company_id: Uuid,
    scope: &str,
) -> Result<(Transaction<'a, Postgres>, String, Value), (StatusCode, Json<Value>)> {
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    verify_company(pool, company_id).await?;
    admission.require_company(company_id)?;
    let mut tx = pool.begin().await.map_err(internal)?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, scope).await?;
    let (actor, governance) =
        super::http_api::revalidate_mutation_admission_tx(&mut tx, headers, admission, scope)
            .await?;
    set_tenant_context(&mut tx, company_id).await?;
    Ok((tx, actor, governance))
}

async fn import_definition(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ImportDefinitionBody>,
) -> Result<Response, (StatusCode, Json<Value>)> {
    let slug = body.slug.trim();
    if !valid_slug(slug) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(
                json!({"error": "slug must be 1-128 lowercase letters, digits, or internal hyphens"}),
            ),
        ));
    }
    let prepared = prepare_definition(&body.source)?;
    let (mut tx, actor, governance) =
        begin_write(&state, &headers, &admission, company_id, MUTATION_SCOPE).await?;

    let inserted_definition_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO company_workflow_definitions(company_id, slug, created_by)
           VALUES($1,$2,$3)
           ON CONFLICT(company_id, slug) DO NOTHING
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(slug)
    .bind(&actor)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let definition_id = match inserted_definition_id {
        Some(id) => id,
        None => sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM company_workflow_definitions WHERE company_id=$1 AND slug=$2",
        )
        .bind(company_id)
        .bind(slug)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?,
    };

    let archived: Option<bool> = sqlx::query_scalar(
        "SELECT archived_at IS NOT NULL FROM company_workflow_definitions WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(definition_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    if archived == Some(true) {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error": "archived workflow definitions cannot receive new versions"})),
        ));
    }

    if let Some(existing) = find_version_by_hash(
        &mut tx,
        company_id,
        definition_id,
        &prepared.definition_hash,
    )
    .await?
    {
        tx.commit().await.map_err(internal)?;
        return Ok((
            StatusCode::OK,
            Json(json!({
                "schema": CATALOG_SCHEMA,
                "created": false,
                "idempotent": true,
                "definitionId": definition_id,
                "version": existing,
            })),
        )
            .into_response());
    }

    let occupied: Option<String> = sqlx::query_scalar(
        "SELECT definition_hash FROM company_workflow_definition_versions WHERE company_id=$1 AND definition_id=$2 AND version=$3",
    )
    .bind(company_id)
    .bind(definition_id)
    .bind(prepared.version)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    if let Some(hash) = occupied {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": "workflow version already exists with different content",
                "existingHash": hash,
                "submittedHash": prepared.definition_hash,
            })),
        ));
    }

    let row = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"INSERT INTO company_workflow_definition_versions
             (company_id, definition_id, version, predecessor_id, source_text,
              source_hash, definition_hash, compiled_ir, provenance, created_by)
           VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)
           ON CONFLICT(definition_id, definition_hash) DO NOTHING
           RETURNING to_jsonb(company_workflow_definition_versions)"#,
    )
    .bind(company_id)
    .bind(definition_id)
    .bind(prepared.version)
    .bind(body.predecessor_version_id)
    .bind(&body.source)
    .bind(&prepared.source_hash)
    .bind(&prepared.definition_hash)
    .bind(SqlxJson(&prepared.definition))
    .bind(SqlxJson(Value::Object(body.provenance)))
    .bind(&actor)
    .fetch_optional(&mut *tx)
    .await
    .map_err(map_insert_error)?;
    let row = match row {
        Some(row) => row,
        None => {
            let existing = find_version_by_hash(
                &mut tx,
                company_id,
                definition_id,
                &prepared.definition_hash,
            )
            .await?
            .ok_or_else(|| internal_message("idempotent workflow version disappeared"))?;
            tx.commit().await.map_err(internal)?;
            return Ok((
                StatusCode::OK,
                Json(json!({
                    "schema": CATALOG_SCHEMA,
                    "created": false,
                    "idempotent": true,
                    "definitionId": definition_id,
                    "version": existing,
                })),
            )
                .into_response());
        }
    };
    let version_id = row.0.get("id").and_then(Value::as_str).unwrap_or_default();
    sqlx::query(
        r#"INSERT INTO company_workflow_definition_promotion_events
             (company_id, definition_id, version_id, status, evidence, created_by)
           VALUES($1,$2,$3,'draft','{}'::jsonb,$4)"#,
    )
    .bind(company_id)
    .bind(definition_id)
    .bind(
        Uuid::parse_str(version_id)
            .map_err(|_| internal_message("inserted version id was invalid"))?,
    )
    .bind(&actor)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "workflow_definition_version_imported",
        "workflow_definition_version",
        version_id,
        json!({
            "definition_id": definition_id,
            "slug": slug,
            "version": prepared.version,
            "definition_hash": prepared.definition_hash,
            "source_hash": prepared.source_hash,
        }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(internal)?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "schema": CATALOG_SCHEMA,
            "created": true,
            "definitionId": definition_id,
            "version": row.0,
            "tree": prepared.tree,
        })),
    )
        .into_response())
}

async fn find_version_by_hash(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    definition_id: Uuid,
    definition_hash: &str,
) -> Result<Option<Value>, (StatusCode, Json<Value>)> {
    Ok(sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"SELECT to_jsonb(v)
           FROM company_workflow_definition_versions v
           WHERE company_id=$1 AND definition_id=$2 AND definition_hash=$3"#,
    )
    .bind(company_id)
    .bind(definition_id)
    .bind(definition_hash)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)?
    .map(|row| row.0))
}

async fn list_definitions(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(query): Query<ListDefinitionsQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let mut tx = begin_read(&state, company_id).await?;
    let rows = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"SELECT jsonb_build_object(
                'id', d.id, 'slug', d.slug, 'createdAt', d.created_at,
                'createdBy', d.created_by, 'archivedAt', d.archived_at,
                'latestVersion', latest.version, 'latestVersionId', latest.id,
                'definitionHash', latest.definition_hash,
                'name', latest.compiled_ir->>'name',
                'description', latest.compiled_ir->>'description',
                'promotionStatus', promotion.status)
           FROM company_workflow_definitions d
           LEFT JOIN LATERAL (
             SELECT v.* FROM company_workflow_definition_versions v
             WHERE v.company_id=d.company_id AND v.definition_id=d.id
             ORDER BY v.version DESC LIMIT 1
           ) latest ON TRUE
           LEFT JOIN LATERAL (
             SELECT e.status FROM company_workflow_definition_promotion_events e
             WHERE e.company_id=d.company_id AND e.version_id=latest.id
             ORDER BY e.sequence DESC LIMIT 1
           ) promotion ON TRUE
           WHERE d.company_id=$1 AND ($2 OR d.archived_at IS NULL)
           ORDER BY d.archived_at NULLS FIRST,d.slug
           LIMIT $3"#,
    )
    .bind(company_id)
    .bind(query.include_archived)
    .bind(query.limit.unwrap_or(100).clamp(1, 500))
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    let definitions = rows.into_iter().map(|row| row.0).collect::<Vec<_>>();
    Ok(Json(json!({
        "schema": CATALOG_SCHEMA,
        "definitions": definitions,
        "count": definitions.len(),
    })))
}

async fn get_definition(
    State(state): State<ConsoleState>,
    Path((company_id, definition_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let mut tx = begin_read(&state, company_id).await?;
    let definition = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"SELECT jsonb_build_object(
                'id',d.id,'slug',d.slug,'createdAt',d.created_at,'createdBy',d.created_by,
                'archivedAt',d.archived_at,'archivedBy',d.archived_by,
                'versions',COALESCE(jsonb_agg(jsonb_build_object(
                    'id',v.id,'version',v.version,'predecessorId',v.predecessor_id,
                    'sourceHash',v.source_hash,'definitionHash',v.definition_hash,
                    'createdAt',v.created_at,'createdBy',v.created_by,
                    'provenance',v.provenance,'promotionStatus',promotion.status
                ) ORDER BY v.version DESC) FILTER (WHERE v.id IS NOT NULL),'[]'::jsonb))
           FROM company_workflow_definitions d
           LEFT JOIN company_workflow_definition_versions v
             ON v.company_id=d.company_id AND v.definition_id=d.id
           LEFT JOIN LATERAL (
             SELECT e.status FROM company_workflow_definition_promotion_events e
             WHERE e.company_id=d.company_id AND e.version_id=v.id
             ORDER BY e.sequence DESC LIMIT 1
           ) promotion ON TRUE
           WHERE d.company_id=$1 AND d.id=$2
           GROUP BY d.id"#,
    )
    .bind(company_id)
    .bind(definition_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    definition
        .map(|row| Json(json!({"schema": CATALOG_SCHEMA, "definition": row.0})))
        .ok_or_else(not_found)
}

async fn get_definition_version(
    State(state): State<ConsoleState>,
    Path((company_id, definition_id, version)): Path<(Uuid, Uuid, i32)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let mut tx = begin_read(&state, company_id).await?;
    let row = load_version(&mut tx, company_id, definition_id, version).await?;
    tx.commit().await.map_err(internal)?;
    row.map(|version| Json(json!({"schema": CATALOG_SCHEMA, "version": version})))
        .ok_or_else(not_found)
}

async fn load_version(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    definition_id: Uuid,
    version: i32,
) -> Result<Option<Value>, (StatusCode, Json<Value>)> {
    Ok(sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"SELECT jsonb_build_object(
                'id',v.id,'definitionId',v.definition_id,'version',v.version,
                'predecessorId',v.predecessor_id,'source',v.source_text,
                'sourceHash',v.source_hash,'definitionHash',v.definition_hash,
                'compiledIr',v.compiled_ir,'provenance',v.provenance,
                'createdAt',v.created_at,'createdBy',v.created_by,
                'promotionEvents',COALESCE((SELECT jsonb_agg(jsonb_build_object(
                    'id',e.id,'sequence',e.sequence,'status',e.status,'evidence',e.evidence,
                    'createdAt',e.created_at,'createdBy',e.created_by)
                    ORDER BY e.sequence)
                  FROM company_workflow_definition_promotion_events e
                  WHERE e.company_id=v.company_id AND e.version_id=v.id),'[]'::jsonb))
           FROM company_workflow_definition_versions v
           WHERE v.company_id=$1 AND v.definition_id=$2 AND v.version=$3"#,
    )
    .bind(company_id)
    .bind(definition_id)
    .bind(version)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)?
    .map(|row| row.0))
}

async fn diff_definition_versions(
    State(state): State<ConsoleState>,
    Path((company_id, definition_id, left_version, right_version)): Path<(Uuid, Uuid, i32, i32)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let mut tx = begin_read(&state, company_id).await?;
    let left = load_version(&mut tx, company_id, definition_id, left_version)
        .await?
        .ok_or_else(not_found)?;
    let right = load_version(&mut tx, company_id, definition_id, right_version)
        .await?
        .ok_or_else(not_found)?;
    tx.commit().await.map_err(internal)?;
    let left_ir = left.get("compiledIr").cloned().unwrap_or(Value::Null);
    let right_ir = right.get("compiledIr").cloned().unwrap_or(Value::Null);
    let mut changes = Vec::new();
    collect_json_changes("", &left_ir, &right_ir, &mut changes);
    Ok(Json(json!({
        "schema": "hsm.company_os.workflow_definition_diff.v1",
        "definitionId": definition_id,
        "leftVersion": left_version,
        "rightVersion": right_version,
        "changed": !changes.is_empty(),
        "changes": changes,
    })))
}

fn collect_json_changes(path: &str, left: &Value, right: &Value, changes: &mut Vec<Value>) {
    if left == right {
        return;
    }
    match (left, right) {
        (Value::Object(left), Value::Object(right)) => {
            let keys = left
                .keys()
                .chain(right.keys())
                .collect::<std::collections::BTreeSet<_>>();
            for key in keys {
                collect_json_changes(
                    &format!("{path}/{}", escape_json_pointer(key)),
                    left.get(key).unwrap_or(&Value::Null),
                    right.get(key).unwrap_or(&Value::Null),
                    changes,
                );
            }
        }
        (Value::Array(left), Value::Array(right)) => {
            for index in 0..left.len().max(right.len()) {
                collect_json_changes(
                    &format!("{path}/{index}"),
                    left.get(index).unwrap_or(&Value::Null),
                    right.get(index).unwrap_or(&Value::Null),
                    changes,
                );
            }
        }
        _ => changes.push(json!({"path": path, "left": left, "right": right})),
    }
}

fn escape_json_pointer(value: &str) -> String {
    value.replace('~', "~0").replace('/', "~1")
}

async fn archive_definition(
    State(state): State<ConsoleState>,
    Path((company_id, definition_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let (mut tx, actor, governance) =
        begin_write(&state, &headers, &admission, company_id, MUTATION_SCOPE).await?;
    let row = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"UPDATE company_workflow_definitions
           SET archived_at=now(),archived_by=$3
           WHERE company_id=$1 AND id=$2 AND archived_at IS NULL
           RETURNING to_jsonb(company_workflow_definitions)"#,
    )
    .bind(company_id)
    .bind(definition_id)
    .bind(&actor)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let row = match row {
        Some(row) => row,
        None => {
            let archived: Option<bool> = sqlx::query_scalar(
                "SELECT archived_at IS NOT NULL FROM company_workflow_definitions WHERE company_id=$1 AND id=$2",
            )
            .bind(company_id)
            .bind(definition_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(internal)?;
            return match archived {
                Some(true) => Err((
                    StatusCode::CONFLICT,
                    Json(json!({"error": "workflow definition is already archived"})),
                )),
                _ => Err(not_found()),
            };
        }
    };
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "workflow_definition_archived",
        "workflow_definition",
        &definition_id.to_string(),
        json!({}),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(json!({"schema": CATALOG_SCHEMA, "definition": row.0})))
}

async fn record_promotion_event(
    State(state): State<ConsoleState>,
    Path((company_id, definition_id, version_id)): Path<(Uuid, Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<PromotionEventBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let status = body.status.trim();
    if !matches!(status, "draft" | "candidate" | "promoted" | "deprecated") {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "invalid promotion status"})),
        ));
    }
    let (mut tx, actor, governance) =
        begin_write(&state, &headers, &admission, company_id, MUTATION_SCOPE).await?;
    let current: Option<String> = sqlx::query_scalar(
        r#"SELECT e.status FROM company_workflow_definition_promotion_events e
           WHERE e.company_id=$1 AND e.definition_id=$2 AND e.version_id=$3
           ORDER BY e.sequence DESC LIMIT 1 FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(definition_id)
    .bind(version_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let Some(current) = current else {
        return Err(not_found());
    };
    if !promotion_transition_allowed(&current, status) {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error": "invalid promotion transition", "from": current, "to": status})),
        ));
    }
    let row = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"INSERT INTO company_workflow_definition_promotion_events
             (company_id,definition_id,version_id,status,evidence,created_by)
           VALUES($1,$2,$3,$4,$5,$6)
           RETURNING to_jsonb(company_workflow_definition_promotion_events)"#,
    )
    .bind(company_id)
    .bind(definition_id)
    .bind(version_id)
    .bind(status)
    .bind(SqlxJson(Value::Object(body.evidence)))
    .bind(&actor)
    .fetch_one(&mut *tx)
    .await
    .map_err(map_promotion_insert_error)?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "workflow_definition_promotion_recorded",
        "workflow_definition_version",
        &version_id.to_string(),
        json!({"from": current, "to": status}),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(
        json!({"schema": CATALOG_SCHEMA, "promotionEvent": row.0}),
    ))
}

fn promotion_transition_allowed(from: &str, to: &str) -> bool {
    matches!(
        (from, to),
        ("draft", "candidate")
            | ("candidate", "promoted")
            | ("candidate", "deprecated")
            | ("promoted", "deprecated")
    )
}

async fn link_definition_to_task(
    State(state): State<ConsoleState>,
    Path((company_id, definition_id, version_id, task_id)): Path<(Uuid, Uuid, Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<LinkTaskBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let (mut tx, actor, governance) =
        begin_write(&state, &headers, &admission, company_id, MUTATION_SCOPE).await?;
    let version = sqlx::query_as::<_, (String, i32, String)>(
        r#"SELECT d.slug,v.version,v.definition_hash
           FROM company_workflow_definitions d
           JOIN company_workflow_definition_versions v
             ON v.company_id=d.company_id AND v.definition_id=d.id
           WHERE d.company_id=$1 AND d.id=$2 AND v.id=$3
             AND d.archived_at IS NULL"#,
    )
    .bind(company_id)
    .bind(definition_id)
    .bind(version_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .ok_or_else(not_found)?;
    let capability = json!({
        "kind": "workflow_definition",
        "ref": version.0,
        "workflow_definition_id": definition_id,
        "workflow_definition_version_id": version_id,
        "version": version.1,
        "content_hash": version.2,
        "required": body.required,
    });
    let current = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"SELECT capability_refs FROM tasks
           WHERE company_id=$1 AND id=$2
           FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .ok_or_else(not_found)?;
    let definition_id_text = definition_id.to_string();
    let version_id_text = version_id.to_string();
    let existing_version = current
        .0
        .as_array()
        .into_iter()
        .flatten()
        .find(|reference| {
            reference.get("kind").and_then(Value::as_str) == Some("workflow_definition")
                && reference
                    .get("workflow_definition_id")
                    .and_then(Value::as_str)
                    == Some(definition_id_text.as_str())
        })
        .map(|reference| {
            reference
                .get("workflow_definition_version_id")
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
    if let Some(existing_version) = &existing_version {
        if existing_version.as_deref() != Some(version_id_text.as_str()) {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "error": "task already links a different immutable version of this workflow definition",
                    "existingVersionId": existing_version,
                    "requestedVersionId": version_id,
                })),
            ));
        }
    }
    let updated = if existing_version.is_some() {
        current
    } else {
        sqlx::query_scalar::<_, SqlxJson<Value>>(
            r#"UPDATE tasks
               SET capability_refs = capability_refs || jsonb_build_array($3::jsonb)
               WHERE company_id=$1 AND id=$2
               RETURNING capability_refs"#,
        )
        .bind(company_id)
        .bind(task_id)
        .bind(SqlxJson(&capability))
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?
    };
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "workflow_definition_linked_to_task",
        "task",
        &task_id.to_string(),
        capability.clone(),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(json!({
        "schema": CATALOG_SCHEMA,
        "taskId": task_id,
        "capabilityRef": capability,
        "capabilityRefs": updated.0,
    })))
}

fn map_insert_error(error: sqlx::Error) -> (StatusCode, Json<Value>) {
    if let sqlx::Error::Database(database) = &error {
        if database.is_unique_violation() {
            return (
                StatusCode::CONFLICT,
                Json(
                    json!({"error": "workflow version conflicts with existing immutable content"}),
                ),
            );
        }
        if database.is_foreign_key_violation() {
            return (
                StatusCode::CONFLICT,
                Json(json!({"error": "workflow predecessor is not a version of this definition"})),
            );
        }
    }
    internal(error)
}

fn map_promotion_insert_error(error: sqlx::Error) -> (StatusCode, Json<Value>) {
    if error
        .as_database_error()
        .and_then(|database| database.code())
        .as_deref()
        == Some("23514")
    {
        return (
            StatusCode::CONFLICT,
            Json(json!({"error": "workflow promotion state changed; reload and retry"})),
        );
    }
    internal(error)
}

fn not_found() -> (StatusCode, Json<Value>) {
    (
        StatusCode::NOT_FOUND,
        Json(json!({"error": "workflow definition or version not found"})),
    )
}

fn internal(error: sqlx::Error) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({"error": error.to_string()})),
    )
}

fn internal_message(message: &str) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({"error": message})),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::PgPool;

    #[test]
    fn slug_contract_is_strict_and_stable() {
        for valid in ["a", "implement-reviewed", "recipe-2"] {
            assert!(valid_slug(valid), "{valid}");
        }
        for invalid in ["", "-bad", "bad-", "Bad", "has space", "has_underscore"] {
            assert!(!valid_slug(invalid), "{invalid}");
        }
    }

    #[test]
    fn source_hash_binds_exact_authored_bytes() {
        assert_eq!(sha256_prefixed(b"a"), sha256_prefixed(b"a"));
        assert_ne!(sha256_prefixed(b"a"), sha256_prefixed(b"a\n"));
    }

    #[test]
    fn structural_diff_is_deterministic_and_pointer_escaped() {
        let left = json!({"root": {"a/b": [1, 2], "same": true}});
        let right = json!({"root": {"a/b": [1, 3], "same": true, "new": "x"}});
        let mut first = Vec::new();
        let mut second = Vec::new();
        collect_json_changes("", &left, &right, &mut first);
        collect_json_changes("", &left, &right, &mut second);
        assert_eq!(first, second);
        assert_eq!(first[0]["path"], "/root/a~1b/1");
        assert_eq!(first[1]["path"], "/root/new");
    }

    #[test]
    fn promotion_transitions_are_forward_only() {
        assert!(promotion_transition_allowed("draft", "candidate"));
        assert!(promotion_transition_allowed("candidate", "promoted"));
        assert!(promotion_transition_allowed("promoted", "deprecated"));
        assert!(!promotion_transition_allowed("promoted", "draft"));
        assert!(!promotion_transition_allowed("draft", "promoted"));
    }

    #[test]
    fn execution_ref_claims_require_exact_immutable_identity() {
        let definition_id = Uuid::new_v4();
        let version_id = Uuid::new_v4();
        let refs = json!([{
            "kind": "workflow_definition",
            "ref": "implement-reviewed",
            "workflow_definition_id": definition_id,
            "workflow_definition_version_id": version_id,
            "version": 3,
            "content_hash": format!("sha256:{}", "a".repeat(64)),
            "required": true,
        }]);
        let claims = workflow_definition_ref_claims(&refs).expect("exact claim");
        assert_eq!(claims.len(), 1);
        assert_eq!(claims[0].workflow_definition_id, definition_id);
        assert_eq!(claims[0].workflow_definition_version_id, version_id);
        assert_eq!(claims[0].version, 3);

        for malformed in [
            json!([{"kind":"workflow_definition","ref":"implement-reviewed"}]),
            json!([{
                "kind":"workflow_definition",
                "ref":"implement-reviewed",
                "workflow_definition_id": definition_id,
                "workflow_definition_version_id": version_id,
                "version": 3,
                "content_hash": format!("sha256:{}", "A".repeat(64)),
            }]),
        ] {
            assert!(workflow_definition_ref_claims(&malformed).is_err());
        }
    }

    async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id")
            .bind(slug)
            .bind(slug)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    async fn seed_definition(pool: &PgPool, company_id: Uuid, slug: &str) -> (Uuid, Uuid) {
        let definition_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_workflow_definitions(company_id,slug,created_by) VALUES($1,$2,'test') RETURNING id",
        )
        .bind(company_id)
        .bind(slug)
        .fetch_one(pool)
        .await
        .unwrap();
        let version_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_workflow_definition_versions
                 (company_id,definition_id,version,source_text,source_hash,
                  definition_hash,compiled_ir,created_by)
               VALUES($1,$2,1,'source',$3,$4,$5,'test') RETURNING id"#,
        )
        .bind(company_id)
        .bind(definition_id)
        .bind(format!("sha256:{}", "a".repeat(64)))
        .bind(format!("sha256:{}", "b".repeat(64)))
        .bind(SqlxJson(json!({
            "schema": "hsm.company_os.workflow_definition.v2",
            "name": slug,
            "version": 1,
            "root": {"kind": "task", "id": "work"},
        })))
        .fetch_one(pool)
        .await
        .unwrap();
        (definition_id, version_id)
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn definition_versions_are_immutable_and_archive_is_one_way(pool: PgPool) {
        let company_id = seed_company(&pool, "workflow-immutable").await;
        let (definition_id, version_id) =
            seed_definition(&pool, company_id, "immutable-recipe").await;

        let rewrite = sqlx::query(
            "UPDATE company_workflow_definition_versions SET source_text='rewritten' WHERE id=$1",
        )
        .bind(version_id)
        .execute(&pool)
        .await
        .expect_err("version rewrite must fail");
        assert_eq!(
            rewrite
                .as_database_error()
                .and_then(|error| error.code())
                .as_deref(),
            Some("23514")
        );

        sqlx::query(
            "UPDATE company_workflow_definitions SET archived_at=now(),archived_by='operator' WHERE id=$1",
        )
        .bind(definition_id)
        .execute(&pool)
        .await
        .unwrap();
        let unarchive = sqlx::query(
            "UPDATE company_workflow_definitions SET archived_at=NULL,archived_by=NULL WHERE id=$1",
        )
        .bind(definition_id)
        .execute(&pool)
        .await
        .expect_err("archive must be one way");
        assert_eq!(
            unarchive
                .as_database_error()
                .and_then(|error| error.code())
                .as_deref(),
            Some("23514")
        );

        let after_archive = sqlx::query(
            r#"INSERT INTO company_workflow_definition_versions
                 (company_id,definition_id,version,source_text,source_hash,
                  definition_hash,compiled_ir,created_by)
               VALUES($1,$2,2,'source-2',$3,$4,$5,'test')"#,
        )
        .bind(company_id)
        .bind(definition_id)
        .bind(format!("sha256:{}", "c".repeat(64)))
        .bind(format!("sha256:{}", "d".repeat(64)))
        .bind(SqlxJson(json!({
            "schema": "hsm.company_os.workflow_definition.v2",
            "name": "immutable-recipe",
            "version": 2,
            "root": {"kind": "task", "id": "work"},
        })))
        .execute(&pool)
        .await
        .expect_err("archived definition must reject versions");
        assert_eq!(
            after_archive
                .as_database_error()
                .and_then(|error| error.code())
                .as_deref(),
            Some("23514")
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn runtime_and_readonly_roles_are_tenant_isolated(pool: PgPool) {
        let first = seed_company(&pool, "workflow-tenant-a").await;
        let second = seed_company(&pool, "workflow-tenant-b").await;
        seed_definition(&pool, first, "tenant-a-recipe").await;
        seed_definition(&pool, second, "tenant-b-recipe").await;

        let mut tx = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_company_readonly")
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query("SELECT company_set_tenant_context($1)")
            .bind(first)
            .execute(&mut *tx)
            .await
            .unwrap();
        let visible: Vec<Uuid> = sqlx::query_scalar(
            "SELECT company_id FROM company_workflow_definitions ORDER BY company_id",
        )
        .fetch_all(&mut *tx)
        .await
        .unwrap();
        assert_eq!(visible, vec![first]);

        sqlx::query("SELECT set_config('app.current_company_id',$1,false)")
            .bind(second.to_string())
            .execute(&mut *tx)
            .await
            .unwrap();
        let forged_count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM company_workflow_definitions")
                .fetch_one(&mut *tx)
                .await
                .unwrap();
        assert_eq!(forged_count, 0, "unsigned tenant GUC must not satisfy RLS");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn version_identity_is_idempotent_and_predecessors_cannot_cross_definitions(
        pool: PgPool,
    ) {
        let company_id = seed_company(&pool, "workflow-version-identity").await;
        let (first_definition, first_version) =
            seed_definition(&pool, company_id, "first-recipe").await;
        let (second_definition, _) = seed_definition(&pool, company_id, "second-recipe").await;

        let duplicate_hash = sqlx::query(
            r#"INSERT INTO company_workflow_definition_versions
                 (company_id,definition_id,version,source_text,source_hash,
                  definition_hash,compiled_ir,created_by)
               VALUES($1,$2,2,'same semantics',$3,$4,$5,'test')"#,
        )
        .bind(company_id)
        .bind(first_definition)
        .bind(format!("sha256:{}", "e".repeat(64)))
        .bind(format!("sha256:{}", "b".repeat(64)))
        .bind(SqlxJson(json!({
            "schema": "hsm.company_os.workflow_definition.v2",
            "name": "first-recipe",
            "version": 2,
            "root": {"kind": "task", "id": "work"},
        })))
        .execute(&pool)
        .await
        .expect_err("same definition hash must be idempotent");
        assert!(
            duplicate_hash
                .as_database_error()
                .is_some_and(|error| error.is_unique_violation())
        );

        let cross_predecessor = sqlx::query(
            r#"INSERT INTO company_workflow_definition_versions
                 (company_id,definition_id,version,predecessor_id,source_text,source_hash,
                  definition_hash,compiled_ir,created_by)
               VALUES($1,$2,2,$3,'new source',$4,$5,$6,'test')"#,
        )
        .bind(company_id)
        .bind(second_definition)
        .bind(first_version)
        .bind(format!("sha256:{}", "f".repeat(64)))
        .bind(format!("sha256:{}", "1".repeat(64)))
        .bind(SqlxJson(json!({
            "schema": "hsm.company_os.workflow_definition.v2",
            "name": "second-recipe",
            "version": 2,
            "root": {"kind": "task", "id": "work"},
        })))
        .execute(&pool)
        .await
        .expect_err("predecessor must belong to same definition");
        assert!(
            cross_predecessor
                .as_database_error()
                .is_some_and(|error| error.is_foreign_key_violation())
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn execution_refs_resolve_exact_catalog_identity_and_refuse_drift(pool: PgPool) {
        let company_id = seed_company(&pool, "workflow-execution-ref").await;
        let (definition_id, version_id) =
            seed_definition(&pool, company_id, "execution-recipe").await;
        let refs = json!([{
            "kind":"workflow_definition",
            "ref":"execution-recipe",
            "workflow_definition_id":definition_id,
            "workflow_definition_version_id":version_id,
            "version":1,
            "content_hash":format!("sha256:{}", "b".repeat(64)),
            "required":true,
        }]);
        let resolved = resolve_execution_refs(&pool, company_id, &refs)
            .await
            .expect("exact ref resolves");
        assert_eq!(resolved.len(), 1);
        assert_eq!(resolved[0].workflow_definition_version_id, version_id);
        assert_eq!(resolved[0].slug, "execution-recipe");

        let mut drifted = refs;
        drifted[0]["content_hash"] = json!(format!("sha256:{}", "c".repeat(64)));
        assert!(
            resolve_execution_refs(&pool, company_id, &drifted)
                .await
                .is_err()
        );
    }
}
