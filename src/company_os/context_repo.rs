//! Context repository HTTP API: layout contract, publish into shared memory (hybrid / “supermemory”), rollback.

use axum::{
    extract::{Extension, Path as AxumPath, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::PgPool;
use std::io::Read;
use std::path::{Path, PathBuf};
use uuid::Uuid;
use walkdir::WalkDir;

type PublishRow = (
    Uuid,
    String,
    String,
    String,
    String,
    Uuid,
    Option<Uuid>,
    Option<String>,
);

use crate::console::ConsoleState;
use crate::harness::context_repo::{
    default_manifest_for_session, ContextRepoManifest, CONTEXT_REPO_FORMAT_VERSION, INDEX_FILE,
    MANIFEST_FILE, NOTES_DIR, SNAPSHOTS_DIR,
};
use crate::harness::context_repo::{repo_root_for_company_home, sanitize_session_key};

use super::company_memory_hybrid as hybrid;
use super::memory_summaries::derive_summary_l0_l1;
use super::no_db;

const MAX_CONTEXT_REPO_FILE_BYTES: u64 = 1024 * 1024;
const MAX_CONTEXT_REPO_TOTAL_BYTES: usize = 4 * 1024 * 1024;
const MAX_CONTEXT_REPO_NOTES: usize = 400;

struct PublishContent {
    manifest_sha: String,
    canonical: String,
    content_sha: String,
    title: String,
}

fn load_publish_content(
    root: PathBuf,
    session_key: String,
) -> Result<PublishContent, (StatusCode, Json<Value>)> {
    let repo_container = root.parent().ok_or_else(|| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "context repo root has no parent directory" })),
        )
    })?;
    let container_meta = std::fs::symlink_metadata(repo_container).map_err(|error| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": format!("context repo container metadata failed: {error}")})),
        )
    })?;
    if container_meta.file_type().is_symlink() || !container_meta.is_dir() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "context repo container must be a real directory" })),
        ));
    }
    let root_meta = std::fs::symlink_metadata(&root).map_err(|error| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": format!("context repo root metadata failed: {error}")})),
        )
    })?;
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "context repo root must be a real directory; call POST .../context-repo/ensure first",
                "repo_root": root.to_string_lossy(),
            })),
        ));
    }
    let manifest_path = root.join(MANIFEST_FILE);
    let index_path = root.join(INDEX_FILE);
    if !manifest_path.is_file() || !index_path.is_file() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(
                json!({ "error": "manifest.json and INDEX.md are required under the context repo root" }),
            ),
        ));
    }
    let manifest_raw = read_context_repo_text(&manifest_path)
        .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))))?;
    let manifest: ContextRepoManifest = serde_json::from_str(&manifest_raw).map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": format!("invalid manifest.json: {e}") })),
        )
    })?;
    if manifest.format_version != CONTEXT_REPO_FORMAT_VERSION {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": format!("unsupported manifest format_version (expected {CONTEXT_REPO_FORMAT_VERSION})"),
            })),
        ));
    }
    let manifest_sha = crate::harness::context_repo::sha256_hex(manifest_raw.as_bytes());
    let index_txt = read_context_repo_text(&index_path)
        .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))))?;
    let mut total_bytes = manifest_raw.len() + index_txt.len();
    let notes_root = root.join(NOTES_DIR);
    let mut note_sections = String::new();
    let notes_meta = std::fs::symlink_metadata(&notes_root);
    if let Ok(meta) = &notes_meta {
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "context repo notes path must be a real directory" })),
            ));
        }
    }
    if notes_meta.is_ok() {
        let mut paths: Vec<PathBuf> = WalkDir::new(&notes_root)
            .into_iter()
            .collect::<Result<Vec<_>, _>>()
            .map_err(|err| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({"error": format!("context repo notes scan failed: {err}")})),
                )
            })?
            .into_iter()
            .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("md"))
            .map(|e| e.path().to_path_buf())
            .collect();
        paths.sort();
        if paths.len() > MAX_CONTEXT_REPO_NOTES {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": format!("too many context repo notes: {} (max {MAX_CONTEXT_REPO_NOTES})", paths.len())
                })),
            ));
        }
        for path in paths {
            let rel = path.strip_prefix(&root).unwrap_or(&path);
            let piece = read_context_repo_text(&path).map_err(|e| {
                (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": e, "path": rel.to_string_lossy() })),
                )
            })?;
            total_bytes = total_bytes.saturating_add(piece.len());
            if total_bytes > MAX_CONTEXT_REPO_TOTAL_BYTES {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Json(json!({
                        "error": format!("context repo publish too large (max {MAX_CONTEXT_REPO_TOTAL_BYTES} bytes)")
                    })),
                ));
            }
            note_sections.push_str(&format!("\n### {}\n\n{}\n", rel.display(), piece));
        }
    } else if let Err(error) = notes_meta {
        if error.kind() != std::io::ErrorKind::NotFound {
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": format!("context repo notes metadata failed: {error}")})),
            ));
        }
    }
    let canonical = format!(
        "## manifest.json (sha256 {})\n{}\n\n## INDEX.md\n{}\n\n## Notes{}",
        manifest_sha, manifest_raw, index_txt, note_sections
    );
    let content_sha = crate::harness::context_repo::sha256_hex(canonical.as_bytes());
    let title = format!(
        "Context repo · {}",
        manifest
            .title
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&session_key)
    );
    Ok(PublishContent {
        manifest_sha,
        canonical,
        content_sha,
        title,
    })
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/context-repo/contract",
            get(get_contract),
        )
        .route(
            "/api/company/companies/:company_id/context-repo/ensure",
            post(post_ensure),
        )
        .route(
            "/api/company/companies/:company_id/context-repo/publish",
            post(post_publish),
        )
        .route(
            "/api/company/companies/:company_id/context-repo/rollback",
            post(post_rollback),
        )
        .route(
            "/api/company/companies/:company_id/context-repo/publishes",
            get(list_publishes),
        )
}

async fn fetch_hsmii_home(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<String, (StatusCode, Json<Value>)> {
    let cell: Option<Option<String>> =
        sqlx::query_scalar("SELECT hsmii_home FROM companies WHERE id = $1")
            .bind(company_id)
            .fetch_optional(pool)
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": e.to_string() })),
                )
            })?;
    let Some(inner) = cell else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "company not found" })),
        ));
    };
    let Some(h) = inner else {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "company has no hsmii_home" })),
        ));
    };
    let t = h.trim();
    if t.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "company has no hsmii_home" })),
        ));
    }
    Ok(t.to_string())
}

fn db_err(ctx: &str, e: &sqlx::Error) -> (StatusCode, Json<Value>) {
    tracing::error!(target: "hsm.context_repo", %ctx, ?e, "context repo db error");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": "Internal database error" })),
    )
}

#[derive(Deserialize)]
struct SessionQuery {
    session_key: String,
}

async fn get_contract(
    State(st): State<ConsoleState>,
    AxumPath(company_id): AxumPath<Uuid>,
    Query(q): Query<SessionQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let sk = q.session_key.trim();
    if sk.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "session_key required" })),
        ));
    }
    let home_str = fetch_hsmii_home(pool, company_id).await?;
    let home = PathBuf::from(&home_str);
    let root = repo_root_for_company_home(&home, sk);
    let rel = format!("context-repos/{}/", sanitize_session_key(sk));
    Ok(Json(json!({
        "contract": {
            "format_version": CONTEXT_REPO_FORMAT_VERSION,
            "expected_paths": crate::harness::context_repo::expected_relative_paths(),
            "company_repo_root_relative": rel,
            "manifest_schema": {
                "format_version": "string (required, use \"1\")",
                "title": "string",
                "session_key": "string",
                "notes_globs": ["glob patterns for markdown (currently unused; every *.md under notes/ is published)"],
                "description": "string"
            }
        },
        "absolute_repo_root": root.to_string_lossy(),
        "exists": root.is_dir(),
    })))
}

#[derive(Deserialize)]
struct EnsureBody {
    session_key: String,
}

async fn post_ensure(
    State(st): State<ConsoleState>,
    AxumPath(company_id): AxumPath<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<EnsureBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let sk = body.session_key.trim();
    if sk.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "session_key required" })),
        ));
    }
    company_exists(pool, company_id).await?;
    let home_str = fetch_hsmii_home(pool, company_id).await?;
    let home = PathBuf::from(&home_str);
    let root = repo_root_for_company_home(&home, sk);
    let layout_root = root.clone();
    let session_key = sk.to_string();
    tokio::task::spawn_blocking(move || -> Result<(), std::io::Error> {
        std::fs::create_dir_all(layout_root.join(NOTES_DIR))?;
        std::fs::create_dir_all(layout_root.join(SNAPSHOTS_DIR))?;
        let manifest_path = layout_root.join(MANIFEST_FILE);
        if !manifest_path.is_file() {
            let manifest = default_manifest_for_session(&session_key);
            let text = serde_json::to_string_pretty(&manifest).unwrap_or_else(|_| "{}".to_string());
            std::fs::write(&manifest_path, text)?;
        }
        let index_path = layout_root.join(INDEX_FILE);
        if !index_path.is_file() {
            let stub = format!(
                "# Context repository index\n\nSession: `{session_key}`\n\nLink key notes under `notes/`.\n"
            );
            std::fs::write(&index_path, stub)?;
        }
        Ok(())
    })
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("context repo layout worker failed: {error}") })),
        )
    })?
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    // All filesystem work above is complete before the transaction opens: holding a pool
    // connection across std::fs calls is the starvation shape this bead removes.
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("context_repo.ensure", &e))?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_WORKSPACE_FILES,
    )
    .await?;
    let (actor, _governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_WORKSPACE_FILES,
    )
    .await?;
    sqlx::query(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1, $2, 'ensure_layout', 'company', $3, $4, 'info')"#,
    )
    .bind(company_id)
    .bind(&actor)
    .bind(company_id.to_string())
    .bind(SqlxJson(json!({
        "session_key": sk,
        "repo_root": root.to_string_lossy(),
    })))
    .execute(&mut *tx)
    .await
    .map_err(|e| db_err("ensure_gov", &e))?;
    tx.commit()
        .await
        .map_err(|e| db_err("context_repo.ensure", &e))?;
    Ok(Json(json!({
        "ok": true,
        "repo_root": root.to_string_lossy(),
    })))
}

async fn company_exists(pool: &PgPool, company_id: Uuid) -> Result<(), (StatusCode, Json<Value>)> {
    let ok: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companies WHERE id = $1)")
        .bind(company_id)
        .fetch_one(pool)
        .await
        .map_err(|e| db_err("company_exists", &e))?;
    if !ok {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "company not found" })),
        ));
    }
    Ok(())
}

#[derive(Deserialize)]
struct PublishBody {
    session_key: String,
    #[serde(default)]
    dry_run: Option<bool>,
}

async fn post_publish(
    State(st): State<ConsoleState>,
    AxumPath(company_id): AxumPath<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<PublishBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let sk = body.session_key.trim();
    if sk.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "session_key required" })),
        ));
    }
    let dry_run = body.dry_run.unwrap_or(false);
    company_exists(pool, company_id).await?;
    let home_str = fetch_hsmii_home(pool, company_id).await?;
    let home = PathBuf::from(&home_str);
    let root = repo_root_for_company_home(&home, sk);
    let read_root = root.clone();
    let read_session_key = sk.to_string();
    let content =
        tokio::task::spawn_blocking(move || load_publish_content(read_root, read_session_key))
            .await
            .map_err(|error| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({"error": format!("context repo reader worker failed: {error}")})),
                )
            })??;
    let PublishContent {
        manifest_sha,
        canonical,
        content_sha,
        title,
    } = content;
    let base_rel = format!("context-repos/{}", sanitize_session_key(sk));
    if dry_run {
        return Ok(Json(json!({
            "ok": true,
            "dry_run": true,
            "manifest_sha256": manifest_sha,
            "content_sha256": content_sha,
            "base_rel_path": base_rel,
            "byte_length": canonical.len(),
        })));
    }
    let (s0, s1) = derive_summary_l0_l1(&title, &canonical);
    let mut tx = pool.begin().await.map_err(|e| db_err("publish_tx", &e))?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_WORKSPACE_FILES,
    )
    .await?;
    let (actor, _governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_WORKSPACE_FILES,
    )
    .await?;
    // Read only after the per-company advisory lock above: a concurrent
    // publish for this session either already committed (and is visible
    // here) or is blocked behind this transaction, so this can no longer
    // compute the same stale predecessor as a racing publish.
    let prev_pub: Option<(Uuid, Uuid)> = sqlx::query_as(
        r#"SELECT id, memory_id FROM company_context_repo_publishes
           WHERE company_id = $1 AND session_key = $2 AND rolled_back_at IS NULL
           ORDER BY created_at DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(sk)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| db_err("publish_prev", &e))?;
    let (previous_publish_id, old_memory_id): (Option<Uuid>, Option<Uuid>) = match prev_pub {
        Some((pid, mid)) => (Some(pid), Some(mid)),
        None => (None, None),
    };
    let mut mem_req = super::memory_arbitrator::MemoryWriteRequest::context_repo_snapshot(
        company_id,
        title.clone(),
        canonical.clone(),
        sk,
        s0,
        s1,
    );
    let memory_id = match super::memory_arbitrator::write_memory_tx(&mut tx, &mut mem_req)
        .await
        .map_err(|e| db_err("publish_insert_memory", &e))?
    {
        super::memory_arbitrator::MemoryWriteTxOutcome::Stored { memory_id, .. } => memory_id,
        super::memory_arbitrator::MemoryWriteTxOutcome::Denied { denial } => {
            let denial_error = denial.error();
            super::memory_arbitrator::rollback_and_persist_memory_denial(pool, tx, denial)
                .await
                .map_err(|e| db_err("publish_memory_denial_receipt", &e))?;
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "code": "memory_admission_denied",
                    "error": denial_error.to_string(),
                })),
            ));
        }
    };
    if let Some(old_id) = old_memory_id {
        sqlx::query(
            r#"INSERT INTO memory_edges (company_id, from_memory_id, to_memory_id, relation_type, confidence, metadata)
               VALUES ($1, $2, $3, 'supersedes', 1.0, $4)
               ON CONFLICT (from_memory_id, to_memory_id, relation_type) DO UPDATE
                 SET confidence = EXCLUDED.confidence, metadata = EXCLUDED.metadata"#,
        )
        .bind(company_id)
        .bind(memory_id)
        .bind(old_id)
        // A publish is the moment the document changed, so its time is the
        // predecessor's valid end. It stays on the edge rather than in
        // valid_to: rollback deletes the edge and must reinstate the
        // predecessor, and widening valid_to again is not allowed.
        .bind(SqlxJson(json!({
            "kind": "context_repo_publish",
            "supersession": "change",
            "effective_at": chrono::Utc::now().to_rfc3339(),
        })))
        .execute(&mut *tx)
        .await
        .map_err(|e| db_err("publish_edge", &e))?;
        sqlx::query(
            "UPDATE company_memory_entries SET is_latest = false WHERE id = $1 AND company_id = $2",
        )
        .bind(old_id)
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| db_err("publish_deprecate_old", &e))?;
    }
    let publish_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_context_repo_publishes
           (company_id, session_key, base_rel_path, manifest_sha256, content_sha256, memory_id, previous_publish_id)
           VALUES ($1, $2, $3, $4, $5, $6, $7)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(sk)
    .bind(&base_rel)
    .bind(&manifest_sha)
    .bind(&content_sha)
    .bind(memory_id)
    .bind(previous_publish_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("publish_row", &e))?;
    sqlx::query(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1, $2, 'publish_snapshot', 'memory', $3, $4, 'info')"#,
    )
    .bind(company_id)
    .bind(&actor)
    .bind(memory_id.to_string())
    .bind(SqlxJson(json!({
        "publish_id": publish_id,
        "session_key": sk,
        "manifest_sha256": manifest_sha,
        "content_sha256": content_sha,
        "previous_publish_id": previous_publish_id,
    })))
    .execute(&mut *tx)
    .await
    .map_err(|e| db_err("publish_gov", &e))?;
    tx.commit()
        .await
        .map_err(|e| db_err("publish_commit", &e))?;
    let pool_e = pool.clone();
    let t = title.clone();
    let b = canonical.clone();
    tokio::spawn(async move {
        hybrid::embed_row_after_write(pool_e, memory_id, t, b).await;
    });
    Ok(Json(json!({
        "ok": true,
        "publish_id": publish_id,
        "memory_id": memory_id,
        "manifest_sha256": manifest_sha,
        "content_sha256": content_sha,
        "supersedes_memory_id": old_memory_id,
    })))
}

fn read_context_repo_text(path: &Path) -> Result<String, String> {
    // Open without following a final-component symlink so a link planted in
    // notes/, manifest.json, or INDEX.md cannot disclose an arbitrary host
    // file. The opened handle's metadata also closes the check-then-open race
    // present in a separate symlink_metadata/read_to_string pair.
    let path_meta =
        std::fs::symlink_metadata(path).map_err(|e| format!("metadata {}: {e}", path.display()))?;
    if path_meta.file_type().is_symlink() {
        return Err(format!(
            "{} is a symlink, which is not allowed in a context repo",
            path.display()
        ));
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    let mut file = options
        .open(path)
        .map_err(|e| format!("open {}: {e}", path.display()))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("metadata {}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("{} is not a regular file", path.display()));
    }
    if meta.len() > MAX_CONTEXT_REPO_FILE_BYTES {
        return Err(format!(
            "{} is larger than {MAX_CONTEXT_REPO_FILE_BYTES} bytes",
            path.display()
        ));
    }
    let mut text = String::with_capacity(meta.len() as usize);
    file.take(MAX_CONTEXT_REPO_FILE_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|e| format!("read {}: {e}", path.display()))?;
    if text.len() as u64 > MAX_CONTEXT_REPO_FILE_BYTES {
        return Err(format!(
            "{} is larger than {MAX_CONTEXT_REPO_FILE_BYTES} bytes",
            path.display()
        ));
    }
    Ok(text)
}

#[derive(Deserialize)]
struct RollbackBody {
    publish_id: Uuid,
}

async fn post_rollback(
    State(st): State<ConsoleState>,
    AxumPath(company_id): AxumPath<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<RollbackBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    company_exists(pool, company_id).await?;
    let mut tx = pool.begin().await.map_err(|e| db_err("rollback_tx", &e))?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_WORKSPACE_FILES,
    )
    .await?;
    let (actor, _governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_WORKSPACE_FILES,
    )
    .await?;
    // Everything below reads and writes under the per-company advisory lock
    // taken above, so a concurrent rollback (of this publish or the session's
    // head) either already committed and is visible here, or is blocked
    // behind this transaction.
    let row: Option<(Uuid, Uuid, Option<Uuid>, String)> = sqlx::query_as(
        r#"SELECT id, memory_id, previous_publish_id, session_key FROM company_context_repo_publishes
           WHERE id = $1 AND company_id = $2 AND rolled_back_at IS NULL"#,
    )
    .bind(body.publish_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| db_err("rollback_fetch", &e))?;
    let Some((pub_id, new_mem, prev_pub, session_key)) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "publish not found or already rolled back" })),
        ));
    };
    let Some(prev_pub_id) = prev_pub else {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "this publish has no previous snapshot to restore" })),
        ));
    };
    // Only the session's current head (the newest non-rolled-back publish)
    // may be rolled back: rolling back an older publish while a newer one is
    // still live would mark two memories is_latest=true at once.
    let head_id: Option<Uuid> = sqlx::query_scalar(
        r#"SELECT id FROM company_context_repo_publishes
           WHERE company_id = $1 AND session_key = $2 AND rolled_back_at IS NULL
           ORDER BY created_at DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(&session_key)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| db_err("rollback_head", &e))?;
    if head_id != Some(pub_id) {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": "only the most recent live publish for this session can be rolled back; roll back the newer publish first"
            })),
        ));
    }
    let prev_mem: Option<Uuid> = sqlx::query_scalar(
        "SELECT memory_id FROM company_context_repo_publishes WHERE id = $1 AND company_id = $2",
    )
    .bind(prev_pub_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| db_err("rollback_prev_mem", &e))?;
    let Some(old_mem) = prev_mem else {
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "previous publish row missing" })),
        ));
    };
    sqlx::query(
        "UPDATE company_memory_entries SET is_latest = false WHERE id = $1 AND company_id = $2",
    )
    .bind(new_mem)
    .bind(company_id)
    .execute(&mut *tx)
    .await
    .map_err(|e| db_err("rollback_new", &e))?;
    sqlx::query(
        "UPDATE company_memory_entries SET is_latest = true WHERE id = $1 AND company_id = $2",
    )
    .bind(old_mem)
    .bind(company_id)
    .execute(&mut *tx)
    .await
    .map_err(|e| db_err("rollback_old", &e))?;
    sqlx::query(
        "DELETE FROM memory_edges WHERE company_id = $1 AND from_memory_id = $2 AND to_memory_id = $3 AND relation_type = 'supersedes'",
    )
    .bind(company_id)
    .bind(new_mem)
    .bind(old_mem)
    .execute(&mut *tx)
    .await
    .map_err(|e| db_err("rollback_edge", &e))?;
    let marked = sqlx::query(
        "UPDATE company_context_repo_publishes SET rolled_back_at = NOW() WHERE id = $1 AND company_id = $2 AND rolled_back_at IS NULL",
    )
    .bind(pub_id)
    .bind(company_id)
    .execute(&mut *tx)
    .await
    .map_err(|e| db_err("rollback_mark", &e))?;
    if marked.rows_affected() == 0 {
        // A concurrent rollback of this same publish committed between the
        // fetch above and this UPDATE (both windows are inside the same
        // per-company advisory lock, but guard the mutation itself too).
        return Err((
            StatusCode::CONFLICT,
            Json(json!({ "error": "publish not found or already rolled back" })),
        ));
    }
    sqlx::query(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1, $2, 'rollback_snapshot', 'memory', $3, $4, 'info')"#,
    )
    .bind(company_id)
    .bind(&actor)
    .bind(old_mem.to_string())
    .bind(SqlxJson(json!({
        "rolled_back_publish_id": pub_id,
        "restored_memory_id": old_mem,
        "deprecated_memory_id": new_mem,
    })))
    .execute(&mut *tx)
    .await
    .map_err(|e| db_err("rollback_gov", &e))?;
    tx.commit()
        .await
        .map_err(|e| db_err("rollback_commit", &e))?;
    Ok(Json(json!({
        "ok": true,
        "restored_memory_id": old_mem,
        "deprecated_memory_id": new_mem,
    })))
}

async fn list_publishes(
    State(st): State<ConsoleState>,
    AxumPath(company_id): AxumPath<Uuid>,
    Query(q): Query<SessionQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let sk = q.session_key.trim();
    if sk.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "session_key required" })),
        ));
    }
    company_exists(pool, company_id).await?;
    let rows: Vec<PublishRow> = sqlx::query_as(
        r#"SELECT id, session_key, base_rel_path, manifest_sha256, content_sha256, memory_id,
                      previous_publish_id, rolled_back_at::text
               FROM company_context_repo_publishes
               WHERE company_id = $1 AND session_key = $2
               ORDER BY created_at DESC
               LIMIT 50"#,
    )
    .bind(company_id)
    .bind(sk)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("list_pub", &e))?;
    let out: Vec<Value> = rows
        .into_iter()
        .map(|(id, session_key, base_rel, msha, csha, mem, prev, rb)| {
            json!({
                "id": id,
                "session_key": session_key,
                "base_rel_path": base_rel,
                "manifest_sha256": msha,
                "content_sha256": csha,
                "memory_id": mem,
                "previous_publish_id": prev,
                "rolled_back_at": rb,
            })
        })
        .collect();
    Ok(Json(json!({ "publishes": out })))
}
