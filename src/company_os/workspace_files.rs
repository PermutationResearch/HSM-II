//! Read/write files under a company's Paperclip `hsmii_home` from the console (path-safe).

use axum::{
    body::Body,
    extract::{Multipart, Path as PathParam, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::Response,
    routing::{get, post},
    Json, Router,
};
use base64::Engine as _;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool, Postgres, Transaction};
use std::path::{Component, Path, PathBuf};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::no_db;
use super::work_package_governance::{
    delegation_enforced_tx, governance_context_tx, redact_secret_text, resolve_principal_tx,
    with_governance, SCOPE_WORKSPACE_FILES,
};

const MAX_READ_BYTES: usize = 2 * 1024 * 1024;
const MAX_WRITE_BYTES: usize = 2 * 1024 * 1024;
/// Binary uploads (PDF, Office exports, images for path storage).
const MAX_UPLOAD_BYTES: usize = 12 * 1024 * 1024;
/// Inline viewer responses for Extend UI document previews.
const MAX_RAW_BYTES: u64 = 32 * 1024 * 1024;
const MAX_LIST_ENTRIES: usize = 800;

const WORKSPACE_MUTATION_SUBJECT: &str = "workspace_path";

async fn authorize_workspace_mutation_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
) -> Result<(String, Value), (StatusCode, Json<Value>)> {
    let (actor, auth) =
        resolve_principal_tx(tx, company_id, headers, "operator", "operator").await?;
    let governance =
        governance_context_tx(tx, company_id, &actor, SCOPE_WORKSPACE_FILES, auth.as_ref())
            .await
            .map_err(workspace_db_err)?;
    let unscoped = governance
        .get("delegation")
        .and_then(|v| v.get("mode"))
        .and_then(Value::as_str)
        == Some("unscoped_bearer");
    if delegation_enforced_tx(tx, company_id)
        .await
        .map_err(workspace_db_err)?
        && unscoped
    {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "delegation required", "scope": SCOPE_WORKSPACE_FILES })),
        ));
    }
    Ok((actor, governance))
}

fn workspace_db_err(error: sqlx::Error) -> (StatusCode, Json<Value>) {
    tracing::error!(error = %error, "workspace governance database operation failed");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": "workspace governance database operation failed" })),
    )
}

struct WorkspaceMutationAuthority {
    actor: String,
    governance: Value,
    intent_id: Uuid,
}

async fn start_workspace_mutation(
    pool: &PgPool,
    company_id: Uuid,
    headers: &HeaderMap,
    operation: &str,
    path_hint: &str,
) -> Result<WorkspaceMutationAuthority, (StatusCode, Json<Value>)> {
    let mut tx = pool.begin().await.map_err(workspace_db_err)?;
    let (actor, governance) = authorize_workspace_mutation_tx(&mut tx, company_id, headers).await?;
    let subject_id = redact_secret_text(path_hint.trim());
    let origin = if governance.get("auth_mode").and_then(Value::as_str) == Some("principal_token") {
        "system"
    } else {
        "external"
    };
    let intent_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, $2, 'workspace_mutation_started', $3, $4, $5, 'info', $6)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(&actor)
    .bind(WORKSPACE_MUTATION_SUBJECT)
    .bind(subject_id)
    .bind(SqlxJson(with_governance(
        json!({ "operation": operation }),
        &governance,
    )))
    .bind(origin)
    .fetch_one(&mut *tx)
    .await
    .map_err(workspace_db_err)?;
    tx.commit().await.map_err(workspace_db_err)?;
    Ok(WorkspaceMutationAuthority {
        actor,
        governance,
        intent_id,
    })
}

async fn complete_workspace_mutation(
    pool: &PgPool,
    company_id: Uuid,
    authority: &WorkspaceMutationAuthority,
    action: &str,
    path: &str,
    result: Value,
) -> Result<(), (StatusCode, Json<Value>)> {
    let mut tx = pool.begin().await.map_err(workspace_db_err)?;
    let origin = if authority
        .governance
        .get("auth_mode")
        .and_then(Value::as_str)
        == Some("principal_token")
    {
        "system"
    } else {
        "external"
    };
    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, $2, $3, $4, $5, $6, 'info', $7)"#,
    )
    .bind(company_id)
    .bind(&authority.actor)
    .bind(action)
    .bind(WORKSPACE_MUTATION_SUBJECT)
    .bind(redact_secret_text(path.trim()))
    .bind(SqlxJson(with_governance(
        json!({ "intent_id": authority.intent_id, "result": result }),
        &authority.governance,
    )))
    .bind(origin)
    .execute(&mut *tx)
    .await
    .map_err(workspace_db_err)?;
    tx.commit().await.map_err(workspace_db_err)
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/workspace/list",
            get(list_workspace),
        )
        .route(
            "/api/company/companies/:company_id/workspace/mkdir",
            post(post_mkdir_workspace),
        )
        // POST delete: works through Next.js proxy and avoids 405 when an older binary omitted DELETE.
        .route(
            "/api/company/companies/:company_id/workspace/file/delete",
            post(post_delete_workspace_file),
        )
        .route(
            "/api/company/companies/:company_id/workspace/file/trash",
            post(post_trash_workspace_file),
        )
        .route(
            "/api/company/companies/:company_id/workspace/file/raw",
            get(get_workspace_file_raw),
        )
        .route(
            "/api/company/companies/:company_id/workspace/file",
            get(get_workspace_file)
                .put(put_workspace_file)
                .delete(delete_workspace_file),
        )
        .route(
            "/api/company/companies/:company_id/workspace/upload",
            post(post_workspace_upload),
        )
        .route(
            "/api/company/companies/:company_id/workspace/colgrep",
            get(get_workspace_colgrep_status).post(post_workspace_colgrep),
        )
        .route(
            "/api/company/companies/:company_id/workspace/document-parse",
            get(get_workspace_document_parse_status).post(post_workspace_document_parse),
        )
}

#[derive(Deserialize)]
struct DocumentParseQuery {
    #[serde(default)]
    path: String,
}

async fn get_workspace_document_parse_status(State(_st): State<ConsoleState>) -> Json<Value> {
    Json(serde_json::to_value(super::document_parse::parser_status()).unwrap_or(json!({})))
}

async fn post_workspace_document_parse(
    State(st): State<ConsoleState>,
    PathParam(company_id): PathParam<Uuid>,
    Query(q): Query<DocumentParseQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rel = q.path.trim();
    if rel.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "query path= required" })),
        ));
    }
    let home = resolve_company_home(pool, company_id).await?;
    let home_canon = canonical_home(&home).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let rel_path =
        parse_rel_path(rel).map_err(|m| (StatusCode::BAD_REQUEST, Json(json!({ "error": m }))))?;
    let file_abs = resolve_under_home(&home_canon, &rel_path)
        .map_err(|m| (StatusCode::BAD_REQUEST, Json(json!({ "error": m }))))?;
    if !file_abs.is_file() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "not a file", "path": rel })),
        ));
    }
    let file_abs_clone = file_abs.clone();
    let out = tokio::task::spawn_blocking(move || {
        super::document_parse::extract_document_path(&file_abs_clone)
    })
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("parse task failed: {e}") })),
        )
    })?;
    match out {
        Ok(result) => Ok(Json(json!({
            "ok": true,
            "path": rel,
            "engine": result.engine,
            "extension": result.extension,
            "char_count": result.text.chars().count(),
            "preview": result.text.chars().take(4000).collect::<String>(),
        }))),
        Err(e) => Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": e,
                "parsers": super::document_parse::parser_status(),
            })),
        )),
    }
}

async fn resolve_company_home(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<PathBuf, (StatusCode, Json<Value>)> {
    let home_cell = fetch_hsmii_home_cell(pool, company_id).await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let Some(home_opt) = home_cell else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "company not found" })),
        ));
    };
    let Some(home_str) = home_opt.filter(|s| !s.trim().is_empty()) else {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "company has no hsmii_home; set it on the company record" })),
        ));
    };
    let home = Path::new(home_str.trim());
    if !home.is_dir() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "hsmii_home is not a directory", "hsmii_home": home_str })),
        ));
    }
    Ok(home.to_path_buf())
}

async fn get_workspace_colgrep_status(
    State(st): State<ConsoleState>,
    PathParam(company_id): PathParam<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let _home = resolve_company_home(pool, company_id).await?;
    Ok(Json(json!({
        "enabled": super::colgrep_bridge::colgrep_enabled(),
        "available": super::colgrep_bridge::colgrep_available(),
        "bin": super::colgrep_bridge::colgrep_bin(),
    })))
}

async fn post_workspace_colgrep(
    State(st): State<ConsoleState>,
    PathParam(company_id): PathParam<Uuid>,
    Json(body): Json<super::colgrep_bridge::ColgrepRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let home = resolve_company_home(pool, company_id).await?;
    let home_clone = home.clone();
    let req = body;
    let out = tokio::task::spawn_blocking(move || {
        super::colgrep_bridge::run_colgrep_for_home(&home_clone, &req)
    })
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("colgrep task join failed: {e}") })),
        )
    })?;
    match out {
        Ok(v) => Ok(Json(v)),
        Err(e) => Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": e, "available": super::colgrep_bridge::colgrep_available() })),
        )),
    }
}

/// `Ok(None)` = company row missing; `Ok(Some(None|""))` = no usable home.
async fn fetch_hsmii_home_cell(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<Option<Option<String>>, sqlx::Error> {
    sqlx::query_scalar::<_, Option<String>>("SELECT hsmii_home FROM companies WHERE id = $1")
        .bind(company_id)
        .fetch_optional(pool)
        .await
}

/// Relative path: only normal components, no `..`, not absolute.
fn parse_rel_path(raw: &str) -> Result<PathBuf, &'static str> {
    let s = raw.trim().replace('\\', "/");
    if s.is_empty() {
        return Ok(PathBuf::new());
    }
    let p = Path::new(&s);
    if p.is_absolute() {
        return Err("path must be relative");
    }
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::Normal(x) => out.push(x),
            Component::CurDir => {}
            Component::ParentDir | Component::Prefix(_) | Component::RootDir => {
                return Err("invalid path component");
            }
        }
    }
    Ok(out)
}

pub(crate) fn canonical_home(home: &Path) -> Result<PathBuf, std::io::Error> {
    std::fs::canonicalize(home)
}

/// Resolve `home` + `rel` and ensure the result stays under `home_canon` (symlink-safe when path exists).
pub(crate) fn resolve_under_home(home_canon: &Path, rel: &Path) -> Result<PathBuf, String> {
    let full = home_canon.join(rel);
    if full.exists() {
        let c = std::fs::canonicalize(&full).map_err(|e| e.to_string())?;
        if !c.starts_with(home_canon) {
            return Err("path escapes workspace root".into());
        }
        return Ok(c);
    }
    let mut anc = full.clone();
    loop {
        if anc.exists() {
            let ac = std::fs::canonicalize(&anc).map_err(|e| e.to_string())?;
            if !ac.starts_with(home_canon) {
                return Err("path escapes workspace root".into());
            }
            return Ok(full);
        }
        let Some(p) = anc.parent() else {
            return Err("invalid path".into());
        };
        if p == home_canon || anc.as_os_str().is_empty() {
            return Ok(full);
        }
        anc = p.to_path_buf();
    }
}

fn rel_display(home_canon: &Path, abs: &Path) -> String {
    abs.strip_prefix(home_canon)
        .ok()
        .and_then(|p| {
            let s = p.to_string_lossy();
            if s.is_empty() {
                None
            } else {
                Some(s.replace('\\', "/"))
            }
        })
        .unwrap_or_default()
}

#[derive(Deserialize)]
struct ListQuery {
    #[serde(default)]
    path: String,
}

async fn list_workspace(
    State(st): State<ConsoleState>,
    PathParam(company_id): PathParam<Uuid>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let home_cell = fetch_hsmii_home_cell(pool, company_id).await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let Some(home_opt) = home_cell else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "company not found" })),
        ));
    };
    let Some(home_str) = home_opt.filter(|s| !s.trim().is_empty()) else {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "company has no hsmii_home; set it on the company record" })),
        ));
    };
    let home = Path::new(home_str.trim());
    if !home.is_dir() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "hsmii_home is not a directory", "hsmii_home": home_str })),
        ));
    }
    let home_canon = canonical_home(home).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let rel = parse_rel_path(&q.path)
        .map_err(|m| (StatusCode::BAD_REQUEST, Json(json!({ "error": m }))))?;
    let dir_abs = resolve_under_home(&home_canon, &rel)
        .map_err(|m| (StatusCode::BAD_REQUEST, Json(json!({ "error": m }))))?;
    if !dir_abs.is_dir() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "not a directory", "path": q.path })),
        ));
    }
    let read_dir = std::fs::read_dir(&dir_abs).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let mut entries: Vec<Value> = Vec::new();
    for item in read_dir {
        let item = item.map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;
        if entries.len() >= MAX_LIST_ENTRIES {
            break;
        }
        let name = item.file_name().to_string_lossy().to_string();
        // Hide dotfiles except `.recycle` (company workspace trash).
        if name.starts_with('.') && name != ".recycle" {
            continue;
        }
        let meta = item.metadata().map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;
        let kind = if meta.is_dir() { "dir" } else { "file" };
        let child_abs = dir_abs.join(&name);
        let path_disp = rel_display(&home_canon, &child_abs);
        let size_bytes = if meta.is_dir() {
            Value::Null
        } else {
            json!(meta.len())
        };
        let modified_at = meta
            .modified()
            .ok()
            .map(|st| DateTime::<Utc>::from(st).to_rfc3339());
        entries.push(json!({
            "name": name,
            "path": path_disp,
            "kind": kind,
            "size_bytes": size_bytes,
            "modified_at": modified_at,
        }));
    }
    entries.sort_by(|a, b| {
        let an = a["name"].as_str().unwrap_or("");
        let bn = b["name"].as_str().unwrap_or("");
        let ad = a["kind"].as_str() == Some("dir");
        let bd = b["kind"].as_str() == Some("dir");
        ad.cmp(&bd)
            .then_with(|| an.to_lowercase().cmp(&bn.to_lowercase()))
    });
    Ok(Json(json!({
        "hsmii_home": home_str,
        "path": rel_display(&home_canon, &dir_abs),
        "entries": entries,
    })))
}

#[derive(Deserialize)]
struct FileQuery {
    path: String,
}

fn mime_from_workspace_path(file_abs: &Path) -> &'static str {
    match file_abs
        .extension()
        .and_then(|s| s.to_str())
        .map(|e| e.to_lowercase())
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "text/plain; charset=utf-8",
        Some("ico") => "image/x-icon",
        Some("pdf") => "application/pdf",
        Some("csv") => "text/csv; charset=utf-8",
        Some("md") | Some("markdown") => "text/markdown; charset=utf-8",
        Some("txt") | Some("log") | Some("jsonl") => "text/plain; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("html") | Some("htm") => "text/plain; charset=utf-8",
        Some("doc") => "application/msword",
        Some("docx") => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        Some("xls") => "application/vnd.ms-excel",
        Some("xlsx") => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        Some("ppt") => "application/vnd.ms-powerpoint",
        Some("pptx") => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        Some("zip") => "application/zip",
        Some("gz") => "application/gzip",
        Some("wasm") => "application/wasm",
        _ => "application/octet-stream",
    }
}

fn inline_content_disposition(file_abs: &Path) -> String {
    let raw_name = file_abs
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("workspace-file");
    let mut safe = String::new();
    for ch in raw_name.chars().take(180) {
        match ch {
            '"' | '\\' | ';' => safe.push('_'),
            c if c.is_control() => safe.push('_'),
            c => safe.push(c),
        }
    }
    if safe.trim().is_empty() {
        safe = "workspace-file".to_string();
    }
    let disposition = match file_abs
        .extension()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("html" | "htm" | "svg") => "attachment",
        _ => "inline",
    };
    format!("{disposition}; filename=\"{safe}\"")
}

async fn get_workspace_file_raw(
    State(st): State<ConsoleState>,
    PathParam(company_id): PathParam<Uuid>,
    Query(q): Query<FileQuery>,
) -> Result<Response, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    if q.path.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "query parameter path is required" })),
        ));
    }
    let home = resolve_company_home(pool, company_id).await?;
    let home_canon = canonical_home(&home).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let rel = parse_rel_path(&q.path)
        .map_err(|m| (StatusCode::BAD_REQUEST, Json(json!({ "error": m }))))?;
    let file_abs = resolve_under_home(&home_canon, &rel)
        .map_err(|m| (StatusCode::BAD_REQUEST, Json(json!({ "error": m }))))?;
    if !file_abs.is_file() {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "not a file", "path": q.path })),
        ));
    }
    let meta = std::fs::metadata(&file_abs).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    if meta.len() > MAX_RAW_BYTES {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(json!({ "error": format!("file larger than {MAX_RAW_BYTES} bytes") })),
        ));
    }
    let bytes = std::fs::read(&file_abs).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime_from_workspace_path(&file_abs))
        .header(header::CONTENT_LENGTH, bytes.len().to_string())
        .header(
            header::CONTENT_DISPOSITION,
            inline_content_disposition(&file_abs),
        )
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(bytes))
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })
}

async fn get_workspace_file(
    State(st): State<ConsoleState>,
    PathParam(company_id): PathParam<Uuid>,
    Query(q): Query<FileQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    if q.path.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "query parameter path is required" })),
        ));
    }
    let home_cell = fetch_hsmii_home_cell(pool, company_id).await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let Some(home_opt) = home_cell else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "company not found" })),
        ));
    };
    let Some(home_str) = home_opt.filter(|s| !s.trim().is_empty()) else {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "company has no hsmii_home" })),
        ));
    };
    let home = Path::new(home_str.trim());
    let home_canon = canonical_home(home).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let rel = parse_rel_path(&q.path)
        .map_err(|m| (StatusCode::BAD_REQUEST, Json(json!({ "error": m }))))?;
    let file_abs = resolve_under_home(&home_canon, &rel)
        .map_err(|m| (StatusCode::BAD_REQUEST, Json(json!({ "error": m }))))?;
    if !file_abs.is_file() {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "not a file", "path": q.path })),
        ));
    }
    let bytes = std::fs::read(&file_abs).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    if bytes.len() > MAX_READ_BYTES {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(json!({ "error": format!("file larger than {MAX_READ_BYTES} bytes") })),
        ));
    }
    let path_disp = rel_display(&home_canon, &file_abs);
    match std::str::from_utf8(&bytes) {
        Ok(text) => Ok(Json(json!({
            "path": path_disp,
            "encoding": "utf-8",
            "content": text,
        }))),
        Err(_) => {
            let mime = mime_from_workspace_path(&file_abs);
            let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
            Ok(Json(json!({
                "path": path_disp,
                "encoding": "base64",
                "content_base64": b64,
                "mime_type": mime,
                "byte_len": bytes.len(),
            })))
        }
    }
}

async fn delete_workspace_file_by_rel_path(
    pool: &PgPool,
    company_id: Uuid,
    rel_path: &str,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    if rel_path.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "path is required" })),
        ));
    }
    let home_cell = fetch_hsmii_home_cell(pool, company_id).await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let Some(home_opt) = home_cell else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "company not found" })),
        ));
    };
    let Some(home_str) = home_opt.filter(|s| !s.trim().is_empty()) else {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "company has no hsmii_home" })),
        ));
    };
    let home = Path::new(home_str.trim());
    let home_canon = canonical_home(home).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let rel = parse_rel_path(rel_path)
        .map_err(|m| (StatusCode::BAD_REQUEST, Json(json!({ "error": m }))))?;
    let file_abs = resolve_under_home(&home_canon, &rel)
        .map_err(|m| (StatusCode::BAD_REQUEST, Json(json!({ "error": m }))))?;
    if !file_abs.is_file() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "not a file (only regular files can be deleted)",
                "path": rel_path,
            })),
        ));
    }
    std::fs::remove_file(&file_abs).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    Ok(Json(json!({
        "ok": true,
        "path": rel_display(&home_canon, &file_abs),
    })))
}

async fn delete_workspace_file(
    State(st): State<ConsoleState>,
    PathParam(company_id): PathParam<Uuid>,
    headers: HeaderMap,
    Query(q): Query<FileQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let authority =
        start_workspace_mutation(pool, company_id, &headers, "delete_file", &q.path).await?;
    let out = delete_workspace_file_by_rel_path(pool, company_id, &q.path).await?;
    let path = out.0["path"].as_str().unwrap_or(q.path.trim()).to_string();
    complete_workspace_mutation(
        pool,
        company_id,
        &authority,
        "workspace_file_deleted",
        &path,
        out.0.clone(),
    )
    .await?;
    Ok(out)
}

#[derive(Deserialize)]
struct DeleteWorkspaceFileBody {
    path: String,
}

async fn post_delete_workspace_file(
    State(st): State<ConsoleState>,
    PathParam(company_id): PathParam<Uuid>,
    headers: HeaderMap,
    Json(body): Json<DeleteWorkspaceFileBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let authority =
        start_workspace_mutation(pool, company_id, &headers, "delete_file", &body.path).await?;
    let out = delete_workspace_file_by_rel_path(pool, company_id, &body.path).await?;
    let path = out.0["path"]
        .as_str()
        .unwrap_or(body.path.trim())
        .to_string();
    complete_workspace_mutation(
        pool,
        company_id,
        &authority,
        "workspace_file_deleted",
        &path,
        out.0.clone(),
    )
    .await?;
    Ok(out)
}

const RECYCLE_REL: &str = ".recycle";

#[derive(Deserialize)]
struct TrashWorkspaceFileBody {
    path: String,
}

/// Move a regular file to `hsmii_home/.recycle/` with a timestamped flattened name (soft delete).
async fn post_trash_workspace_file(
    State(st): State<ConsoleState>,
    PathParam(company_id): PathParam<Uuid>,
    headers: HeaderMap,
    Json(body): Json<TrashWorkspaceFileBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let authority =
        start_workspace_mutation(pool, company_id, &headers, "trash_file", &body.path).await?;
    if body.path.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "path is required" })),
        ));
    }
    let home_cell = fetch_hsmii_home_cell(pool, company_id).await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let Some(home_opt) = home_cell else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "company not found" })),
        ));
    };
    let Some(home_str) = home_opt.filter(|s| !s.trim().is_empty()) else {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "company has no hsmii_home" })),
        ));
    };
    let home = Path::new(home_str.trim());
    let home_canon = canonical_home(home).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let rel = parse_rel_path(&body.path)
        .map_err(|m| (StatusCode::BAD_REQUEST, Json(json!({ "error": m }))))?;
    let rel_disp = rel.to_string_lossy().replace('\\', "/");
    if rel_disp == RECYCLE_REL || rel_disp.starts_with(&format!("{}/", RECYCLE_REL)) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "file is already under .recycle; delete permanently instead",
                "path": body.path,
            })),
        ));
    }
    let file_abs = resolve_under_home(&home_canon, &rel)
        .map_err(|m| (StatusCode::BAD_REQUEST, Json(json!({ "error": m }))))?;
    if !file_abs.is_file() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "not a regular file (only files can be moved to recycle)",
                "path": body.path,
            })),
        ));
    }
    let recycle_root = resolve_under_home(&home_canon, Path::new(RECYCLE_REL))
        .map_err(|m| (StatusCode::BAD_REQUEST, Json(json!({ "error": m }))))?;
    std::fs::create_dir_all(&recycle_root).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let recycle_canon = std::fs::canonicalize(&recycle_root).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    if !recycle_canon.starts_with(&home_canon) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "recycle path escapes workspace root" })),
        ));
    }

    let ts = Utc::now().format("%Y%m%dT%H%M%SZ");
    let flat: String = rel_disp.chars().filter(|c| *c != '\0').collect();
    let flat = flat.replace('/', "__");
    let flat = if flat.is_empty() {
        "unnamed".to_string()
    } else if flat.len() > 180 {
        format!("{}…{}", &flat[..120], flat.len())
    } else {
        flat
    };

    let from_disp = rel_display(&home_canon, &file_abs);
    let mut dest_abs = recycle_canon.join(format!("{}__{}", ts, flat));
    let mut n = 0u32;
    while dest_abs.exists() {
        n += 1;
        if n > 500 {
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "could not allocate unique recycle name" })),
            ));
        }
        dest_abs = recycle_canon.join(format!("{}__{}_{}", ts, flat, n));
    }

    std::fs::rename(&file_abs, &dest_abs).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let to_disp = rel_display(&home_canon, &dest_abs);

    let payload = json!({ "ok": true, "from": from_disp, "to": to_disp });
    complete_workspace_mutation(
        pool,
        company_id,
        &authority,
        "workspace_file_trashed",
        &from_disp,
        payload.clone(),
    )
    .await?;

    Ok(Json(payload))
}

#[derive(Deserialize)]
struct MkdirBody {
    path: String,
}

/// Create a directory (and parents) under `hsmii_home`, like `mkdir -p`.
async fn post_mkdir_workspace(
    State(st): State<ConsoleState>,
    PathParam(company_id): PathParam<Uuid>,
    headers: HeaderMap,
    Json(body): Json<MkdirBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    if body.path.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "path is required" })),
        ));
    }
    let authority =
        start_workspace_mutation(pool, company_id, &headers, "mkdir", &body.path).await?;
    let home_cell = fetch_hsmii_home_cell(pool, company_id).await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let Some(home_opt) = home_cell else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "company not found" })),
        ));
    };
    let Some(home_str) = home_opt.filter(|s| !s.trim().is_empty()) else {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "company has no hsmii_home" })),
        ));
    };
    let home = Path::new(home_str.trim());
    let home_canon = canonical_home(home).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let rel = parse_rel_path(&body.path)
        .map_err(|m| (StatusCode::BAD_REQUEST, Json(json!({ "error": m }))))?;
    let dir_abs = resolve_under_home(&home_canon, &rel)
        .map_err(|m| (StatusCode::BAD_REQUEST, Json(json!({ "error": m }))))?;
    if dir_abs.exists() {
        if dir_abs.is_dir() {
            let canon = std::fs::canonicalize(&dir_abs).map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": e.to_string() })),
                )
            })?;
            if !canon.starts_with(&home_canon) {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": "path escapes workspace root" })),
                ));
            }
            let path = rel_display(&home_canon, &canon);
            let payload = json!({
                "ok": true,
                "path": path,
                "created": false,
            });
            complete_workspace_mutation(
                pool,
                company_id,
                &authority,
                "workspace_directory_ensured",
                &path,
                payload.clone(),
            )
            .await?;
            return Ok(Json(payload));
        }
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "path exists but is not a directory", "path": body.path })),
        ));
    }
    std::fs::create_dir_all(&dir_abs).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let canon = std::fs::canonicalize(&dir_abs).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    if !canon.starts_with(&home_canon) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "path escapes workspace root" })),
        ));
    }
    let path = rel_display(&home_canon, &canon);
    let payload = json!({
        "ok": true,
        "path": path,
        "created": true,
    });
    complete_workspace_mutation(
        pool,
        company_id,
        &authority,
        "workspace_directory_created",
        &path,
        payload.clone(),
    )
    .await?;
    Ok(Json(payload))
}

fn sanitize_upload_filename(raw: &str) -> Result<String, &'static str> {
    let name = raw.trim().replace('\\', "/");
    let base = Path::new(&name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim();
    if base.is_empty() || base == "." || base == ".." {
        return Err("invalid filename");
    }
    if base.contains('/') || base.contains('\0') {
        return Err("filename must not contain path separators");
    }
    Ok(base.to_string())
}

#[derive(Deserialize)]
struct PutFileBody {
    path: String,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    content_base64: Option<String>,
}

async fn put_workspace_file(
    State(st): State<ConsoleState>,
    PathParam(company_id): PathParam<Uuid>,
    headers: HeaderMap,
    Json(body): Json<PutFileBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    if body.path.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "path is required" })),
        ));
    }
    let authority =
        start_workspace_mutation(pool, company_id, &headers, "write_file", &body.path).await?;
    let write_bytes = if let Some(b64) = body
        .content_base64
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        base64::engine::general_purpose::STANDARD
            .decode(b64)
            .map_err(|_| {
                (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": "invalid content_base64" })),
                )
            })?
    } else {
        let content = body.content.as_deref().unwrap_or("").to_string();
        if content.len() > MAX_WRITE_BYTES {
            return Err((
                StatusCode::PAYLOAD_TOO_LARGE,
                Json(json!({ "error": format!("content larger than {MAX_WRITE_BYTES} bytes") })),
            ));
        }
        content.into_bytes()
    };
    if write_bytes.len() > MAX_UPLOAD_BYTES {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(json!({ "error": format!("payload larger than {MAX_UPLOAD_BYTES} bytes") })),
        ));
    }
    let home_cell = fetch_hsmii_home_cell(pool, company_id).await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let Some(home_opt) = home_cell else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "company not found" })),
        ));
    };
    let Some(home_str) = home_opt.filter(|s| !s.trim().is_empty()) else {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "company has no hsmii_home" })),
        ));
    };
    let home = Path::new(home_str.trim());
    let home_canon = canonical_home(home).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let rel = parse_rel_path(&body.path)
        .map_err(|m| (StatusCode::BAD_REQUEST, Json(json!({ "error": m }))))?;
    let file_abs = resolve_under_home(&home_canon, &rel)
        .map_err(|m| (StatusCode::BAD_REQUEST, Json(json!({ "error": m }))))?;
    let parent = file_abs.parent().ok_or_else(|| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid file path" })),
        )
    })?;
    if !parent.exists() {
        std::fs::create_dir_all(parent).map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;
    }
    let parent_canon = std::fs::canonicalize(parent).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    if !parent_canon.starts_with(&home_canon) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "path escapes workspace root" })),
        ));
    }
    crate::fs_atomic::write_atomic(&file_abs, &write_bytes).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let mut out = json!({
        "ok": true,
        "path": rel_display(&home_canon, &file_abs),
        "byte_len": write_bytes.len(),
        "encoding": if body.content_base64.is_some() { "base64" } else { "utf-8" },
    });
    if file_abs.extension().and_then(|e| e.to_str()) == Some("pdf") {
        match super::pdf_text::extract_pdf_text_detailed(&write_bytes) {
            Ok(detail) => {
                out["pdf_text_chars"] = json!(detail.text.chars().count());
                out["pdf_extract_ok"] = json!(true);
                out["pdf_extract_method"] = json!(match detail.method {
                    super::pdf_text::PdfExtractMethod::Native => "native",
                    super::pdf_text::PdfExtractMethod::StreamFallback => "stream",
                    super::pdf_text::PdfExtractMethod::Ocr => "ocr",
                });
            }
            Err(e) => {
                out["pdf_extract_ok"] = json!(false);
                out["pdf_extract_error"] = json!(e);
            }
        }
    }
    let path = out["path"].as_str().unwrap_or(body.path.trim()).to_string();
    complete_workspace_mutation(
        pool,
        company_id,
        &authority,
        "workspace_file_written",
        &path,
        out.clone(),
    )
    .await?;
    Ok(Json(out))
}

#[derive(Deserialize)]
struct UploadQuery {
    /// Relative directory under `hsmii_home` (e.g. `agents/corey/docs`).
    #[serde(default)]
    dir: String,
    /// When `1` or `true`, queue memory ingest for the saved file.
    #[serde(default)]
    auto_index: Option<String>,
}

async fn post_workspace_upload(
    State(st): State<ConsoleState>,
    PathParam(company_id): PathParam<Uuid>,
    headers: HeaderMap,
    Query(q): Query<UploadQuery>,
    mut multipart: Multipart,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let authority =
        start_workspace_mutation(pool, company_id, &headers, "upload_file", q.dir.trim()).await?;
    let home_cell = fetch_hsmii_home_cell(pool, company_id).await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let Some(home_opt) = home_cell else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "company not found" })),
        ));
    };
    let Some(home_str) = home_opt.filter(|s| !s.is_empty()) else {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "company has no hsmii_home" })),
        ));
    };
    let home = Path::new(home_str.trim());
    let home_canon = canonical_home(home).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    let mut file_bytes: Option<Vec<u8>> = None;
    let mut filename: Option<String> = None;
    while let Ok(Some(field)) = multipart.next_field().await {
        match field.name() {
            Some("file") => {
                filename = field.file_name().map(|s| s.to_string());
                let data = field.bytes().await.map_err(|e| {
                    (
                        StatusCode::BAD_REQUEST,
                        Json(json!({ "error": e.to_string() })),
                    )
                })?;
                if data.len() > MAX_UPLOAD_BYTES {
                    return Err((
                        StatusCode::PAYLOAD_TOO_LARGE,
                        Json(
                            json!({ "error": format!("file larger than {MAX_UPLOAD_BYTES} bytes") }),
                        ),
                    ));
                }
                file_bytes = Some(data.to_vec());
            }
            Some("filename") => {
                if let Ok(text) = field.text().await {
                    let t = text.trim();
                    if !t.is_empty() {
                        filename = Some(t.to_string());
                    }
                }
            }
            _ => {}
        }
    }
    let bytes = file_bytes.ok_or_else(|| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "multipart field 'file' required" })),
        )
    })?;
    let safe_name = sanitize_upload_filename(filename.as_deref().unwrap_or("upload.bin"))
        .map_err(|m| (StatusCode::BAD_REQUEST, Json(json!({ "error": m }))))?;
    let dir_rel = parse_rel_path(q.dir.trim())
        .map_err(|m| (StatusCode::BAD_REQUEST, Json(json!({ "error": m }))))?;
    let file_rel = if dir_rel.as_os_str().is_empty() {
        PathBuf::from(&safe_name)
    } else {
        dir_rel.join(&safe_name)
    };
    let file_abs = resolve_under_home(&home_canon, &file_rel)
        .map_err(|m| (StatusCode::BAD_REQUEST, Json(json!({ "error": m }))))?;
    let parent = file_abs.parent().ok_or_else(|| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid file path" })),
        )
    })?;
    std::fs::create_dir_all(parent).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let parent_canon = std::fs::canonicalize(parent).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    if !parent_canon.starts_with(&home_canon) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "path escapes workspace root" })),
        ));
    }
    crate::fs_atomic::write_atomic(&file_abs, &bytes).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let path_disp = rel_display(&home_canon, &file_abs);
    let mut out = json!({
        "ok": true,
        "path": path_disp,
        "byte_len": bytes.len(),
        "filename": safe_name,
    });
    let mut extracted_text: Option<String> = None;
    if file_abs.extension().and_then(|e| e.to_str()) == Some("pdf") {
        match super::pdf_text::extract_pdf_text_detailed(&bytes) {
            Ok(detail) => {
                out["pdf_extract_ok"] = json!(true);
                out["pdf_text_chars"] = json!(detail.text.chars().count());
                out["pdf_extract_method"] = json!(match detail.method {
                    super::pdf_text::PdfExtractMethod::Native => "native",
                    super::pdf_text::PdfExtractMethod::StreamFallback => "stream",
                    super::pdf_text::PdfExtractMethod::Ocr => "ocr",
                });
                if let Some(n) = detail.page_count {
                    out["pdf_ocr_pages"] = json!(n);
                }
                extracted_text = Some(detail.text);
            }
            Err(e) => {
                out["pdf_extract_ok"] = json!(false);
                out["pdf_extract_error"] = json!(e);
            }
        }
    }
    complete_workspace_mutation(
        pool,
        company_id,
        &authority,
        "workspace_file_uploaded",
        &path_disp,
        out.clone(),
    )
    .await?;
    let auto_index = q
        .auto_index
        .as_deref()
        .map(|s| matches!(s.trim(), "1" | "true" | "yes" | "on"))
        .unwrap_or(false);
    if auto_index {
        match super::memory_engine::enqueue_workspace_file_ingest(
            pool,
            company_id,
            &path_disp,
            extracted_text,
        )
        .await
        {
            Ok(ingest) => {
                out["ingest"] = ingest;
            }
            Err(e) => {
                out["ingest"] = json!({ "queued": false, "error": e.to_string() });
            }
        }
    }
    Ok(Json(out))
}

/// One Markdown instruction file under an agent pack folder (`agents/<name>/…`).
#[derive(Debug, Serialize)]
pub struct AgentInstructionFile {
    pub path: String,
    pub name: String,
    pub size_bytes: u64,
    pub modified_at: Option<String>,
}

/// Walk `agents/<agent_folder_name>/` for `.md` files up to `max_depth` levels below that folder
/// (depth 0 = files in the agent root only; depth 4 = common nested layouts).
pub fn list_agent_markdown_instructions(
    hsmii_home_trimmed: &str,
    agent_folder_name: &str,
    max_depth: u32,
    max_files: usize,
) -> Result<Vec<AgentInstructionFile>, String> {
    let name = agent_folder_name.trim();
    if name.is_empty() {
        return Ok(Vec::new());
    }
    let home = Path::new(hsmii_home_trimmed.trim());
    if !home.is_dir() {
        return Err("hsmii_home is not a directory".into());
    }
    let home_canon = canonical_home(home).map_err(|e| e.to_string())?;
    let rel = parse_rel_path(&format!("agents/{name}")).map_err(|m| m.to_string())?;
    let agent_root = resolve_under_home(&home_canon, &rel)?;
    if !agent_root.is_dir() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    walk_agent_markdown(&agent_root, &home_canon, max_depth, max_files, &mut out)?;
    out.sort_by(|a, b| a.path.to_lowercase().cmp(&b.path.to_lowercase()));
    Ok(out)
}

fn walk_agent_markdown(
    dir: &Path,
    home_canon: &Path,
    remaining_depth: u32,
    max_files: usize,
    out: &mut Vec<AgentInstructionFile>,
) -> Result<(), String> {
    if out.len() >= max_files {
        return Ok(());
    }
    let rd = std::fs::read_dir(dir).map_err(|e| e.to_string())?;
    let mut subdirs: Vec<PathBuf> = Vec::new();
    for item in rd {
        let item = item.map_err(|e| e.to_string())?;
        let fname = item.file_name().to_string_lossy().to_string();
        if fname.starts_with('.') {
            continue;
        }
        let p = item.path();
        let meta = item.metadata().map_err(|e| e.to_string())?;
        if meta.is_file() {
            if !fname.to_lowercase().ends_with(".md") {
                continue;
            }
            let canon = std::fs::canonicalize(&p).map_err(|e| e.to_string())?;
            if !canon.starts_with(home_canon) {
                continue;
            }
            let path = rel_display(home_canon, &canon);
            let modified_at = meta
                .modified()
                .ok()
                .map(|st| DateTime::<Utc>::from(st).to_rfc3339());
            out.push(AgentInstructionFile {
                path,
                name: fname,
                size_bytes: meta.len(),
                modified_at,
            });
        } else if meta.is_dir() {
            subdirs.push(p);
        }
    }
    if remaining_depth > 0 {
        for sub in subdirs {
            walk_agent_markdown(&sub, home_canon, remaining_depth - 1, max_files, out)?;
            if out.len() >= max_files {
                break;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod governance_tests {
    use super::super::work_package_governance::{
        hash_principal_token, known_scopes, PRINCIPAL_TOKEN_HEADER,
    };
    use super::*;

    #[test]
    fn active_workspace_documents_are_forced_to_download_as_inert_content() {
        for name in ["report.html", "diagram.svg"] {
            let path = Path::new(name);
            assert_eq!(mime_from_workspace_path(path), "text/plain; charset=utf-8");
            assert!(
                inline_content_disposition(path).starts_with("attachment;"),
                "{name} must not execute in the authenticated application origin"
            );
        }
        assert_eq!(
            mime_from_workspace_path(Path::new("photo.png")),
            "image/png"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn enforced_workspace_put_requires_an_authenticated_principal(pool: PgPool) {
        let root =
            std::env::temp_dir().join(format!("hsm-workspace-governance-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&root).expect("workspace root");
        let company_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
               VALUES ($1, 'Workspace Governance', $2,
                       '{"work_package_policy":{"enforce_delegation":true}}')
               RETURNING id"#,
        )
        .bind(format!("workspace-governance-{}", Uuid::new_v4()))
        .bind(root.to_string_lossy().as_ref())
        .fetch_one(&pool)
        .await
        .expect("company");
        let state = ConsoleState::new(root.clone(), Some(pool));

        let denied = put_workspace_file(
            State(state),
            PathParam(company_id),
            HeaderMap::new(),
            Json(PutFileBody {
                path: "blocked.txt".into(),
                content: Some("must not be written".into()),
                content_base64: None,
            }),
        )
        .await
        .expect_err("enforced workspace mutation must require principal authentication");

        assert_eq!(denied.0, StatusCode::UNAUTHORIZED);
        assert!(!root.join("blocked.txt").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn scoped_workspace_put_writes_system_governance_receipt(pool: PgPool) {
        assert!(
            known_scopes().contains(&"company_os:workspace_files"),
            "workspace authority must be independently grantable"
        );
        let root = std::env::temp_dir().join(format!("hsm-workspace-receipt-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&root).expect("workspace root");
        let company_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
               VALUES ($1, 'Workspace Receipt', $2,
                       '{"work_package_policy":{"enforce_delegation":true}}')
               RETURNING id"#,
        )
        .bind(format!("workspace-receipt-{}", Uuid::new_v4()))
        .bind(root.to_string_lossy().as_ref())
        .fetch_one(&pool)
        .await
        .expect("company");
        let owner_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role) VALUES($1,'owner','owner') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("owner");
        let worker_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role) VALUES($1,'worker','worker') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("worker");
        let token = "hsmp_workspace_receipt_test";
        sqlx::query(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,created_by,principal_kind,principal_id)
               VALUES($1,'worker',$2,'owner','company_agent',$3)"#,
        )
        .bind(company_id)
        .bind(hash_principal_token(token))
        .bind(worker_id)
        .execute(&pool)
        .await
        .expect("worker token");
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,
                grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES($1,'owner','worker',$2,now()+interval '1 hour',
                      'company_agent',$3,'company_agent',$4)"#,
        )
        .bind(company_id)
        .bind(SCOPE_WORKSPACE_FILES)
        .bind(owner_id)
        .bind(worker_id)
        .execute(&pool)
        .await
        .expect("delegation");
        let state = ConsoleState::new(root.clone(), Some(pool.clone()));
        let mut headers = HeaderMap::new();
        headers.insert(PRINCIPAL_TOKEN_HEADER, token.parse().expect("header"));

        let written = put_workspace_file(
            State(state),
            PathParam(company_id),
            headers,
            Json(PutFileBody {
                path: "governed.txt".into(),
                content: Some("governed".into()),
                content_base64: None,
            }),
        )
        .await
        .expect("scoped write");
        assert_eq!(written.0["ok"], true);

        let receipt: (String, String, String, String) = sqlx::query_as(
            r#"SELECT origin, actor, payload->'governance'->>'scope',
                      payload->'governance'->'delegation'->>'mode'
               FROM governance_events
               WHERE company_id=$1 AND action='workspace_file_written'"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("workspace receipt");
        assert_eq!(receipt.0, "system");
        assert_eq!(receipt.1, "worker");
        assert_eq!(receipt.2, SCOPE_WORKSPACE_FILES);
        assert_eq!(receipt.3, "delegated");
        let _ = std::fs::remove_dir_all(root);
    }
}
