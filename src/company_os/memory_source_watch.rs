use std::time::Duration;

use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::FromRow;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;
use crate::tools::security::validate_outbound_url;

const WORKER_NAME: &str = "memory_source_watch";
const TICK_INTERVAL: Duration = Duration::from_secs(60);
const MAX_WATCHES_PER_COMPANY: i64 = 100;
const MAX_DUE_PER_COMPANY: i64 = 8;
const DEFAULT_REFRESH_SECONDS: i32 = 86_400;
const MIN_REFRESH_SECONDS: i32 = 3_600;
const MAX_REFRESH_SECONDS: i32 = 2_592_000;

type ApiError = (StatusCode, Json<Value>);

#[derive(Clone, Debug, Serialize, FromRow)]
struct MemorySourceWatch {
    id: Uuid,
    company_id: Uuid,
    source_uri: String,
    title: Option<String>,
    tags: Vec<String>,
    refresh_interval_seconds: i32,
    enabled: bool,
    next_refresh_at: DateTime<Utc>,
    last_checked_at: Option<DateTime<Utc>>,
    last_refreshed_at: Option<DateTime<Utc>>,
    latest_artifact_id: Option<Uuid>,
    latest_checksum: Option<String>,
    last_error: Option<String>,
    created_by: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateMemorySourceWatch {
    url: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    refresh_interval_seconds: Option<i32>,
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/memory/source-watches",
            get(list_source_watches).post(create_source_watch),
        )
        .route(
            "/api/company/companies/:company_id/memory/source-watches/:watch_id/refresh",
            post(request_source_refresh),
        )
        .route(
            "/api/company/companies/:company_id/memory/source-watches/:watch_id/disable",
            post(disable_source_watch),
        )
}

fn no_db() -> ApiError {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(json!({"error":"Company OS database is not configured"})),
    )
}

fn db_error(context: &str, error: sqlx::Error) -> ApiError {
    tracing::error!(target: "hsm.memory_source_watch", %context, %error, "memory source watch database error");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({"error":"Internal database error"})),
    )
}

fn bad_request(message: impl Into<String>) -> ApiError {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({"error":message.into()})),
    )
}

async fn authorize_mutation_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
    admission: &super::http_api::VerifiedMutationAdmission,
) -> Result<(String, Value), ApiError> {
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        tx,
        company_id,
        super::work_package_governance::SCOPE_MEMORY,
    )
    .await?;
    super::http_api::revalidate_mutation_admission_tx(
        tx,
        headers,
        admission,
        super::work_package_governance::SCOPE_MEMORY,
    )
    .await
}

async fn list_source_watches(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    let Some(pool) = state.company_db.as_ref() else {
        return Err(no_db());
    };
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db_error("list transaction", error))?;
    let watches: Vec<MemorySourceWatch> = sqlx::query_as(
        r#"SELECT id, company_id, source_uri, title, tags, refresh_interval_seconds, enabled,
                  next_refresh_at, last_checked_at, last_refreshed_at, latest_artifact_id,
                  latest_checksum, last_error, created_by, created_at, updated_at
           FROM public.company_memory_source_watches
           WHERE company_id = $1
           ORDER BY created_at DESC, id
           LIMIT 100"#,
    )
    .bind(company_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|error| db_error("list watches", error))?;
    tx.commit()
        .await
        .map_err(|error| db_error("list commit", error))?;
    Ok(Json(json!({"watches":watches})))
}

async fn create_source_watch(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<CreateMemorySourceWatch>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let Some(pool) = state.company_db.as_ref() else {
        return Err(no_db());
    };
    let url = body.url.trim();
    if url.is_empty() {
        return Err(bad_request("url required"));
    }
    let source_uri = validate_outbound_url(url)
        .map_err(|error| bad_request(super::work_package_governance::redact_secret_text(&error)))?
        .to_string();
    if source_uri.len() > 4096 {
        return Err(bad_request("url exceeds 4096 characters"));
    }
    let interval = body
        .refresh_interval_seconds
        .unwrap_or(DEFAULT_REFRESH_SECONDS);
    if !(MIN_REFRESH_SECONDS..=MAX_REFRESH_SECONDS).contains(&interval) {
        return Err(bad_request(
            "refresh_interval_seconds must be between 3600 and 2592000",
        ));
    }
    if body.tags.len() > 32 {
        return Err(bad_request("at most 32 tags are allowed"));
    }
    let tags = body
        .tags
        .into_iter()
        .map(|tag| tag.trim().to_string())
        .filter(|tag| !tag.is_empty())
        .collect::<Vec<_>>();
    if tags.iter().any(|tag| tag.chars().count() > 128) {
        return Err(bad_request("tags must not exceed 128 characters"));
    }
    let title = body
        .title
        .map(|title| title.trim().to_string())
        .filter(|title| !title.is_empty());
    if title
        .as_ref()
        .is_some_and(|title| title.chars().count() > 200)
    {
        return Err(bad_request("title must not exceed 200 characters"));
    }

    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_error("create transaction", error))?;
    let (actor, governance) =
        authorize_mutation_tx(&mut tx, company_id, &headers, &admission).await?;
    let active_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM public.company_memory_source_watches WHERE company_id=$1 AND enabled",
    )
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| db_error("count watches", error))?;
    if active_count >= MAX_WATCHES_PER_COMPANY {
        return Err((
            StatusCode::TOO_MANY_REQUESTS,
            Json(
                json!({"error":"company source watch limit reached","limit":MAX_WATCHES_PER_COMPANY}),
            ),
        ));
    }
    let watch: MemorySourceWatch = sqlx::query_as(
        r#"INSERT INTO public.company_memory_source_watches (
               company_id, source_uri, title, tags, refresh_interval_seconds,
               enabled, next_refresh_at, created_by
           ) VALUES ($1,$2,$3,$4,$5,TRUE,now(),$6)
           RETURNING id, company_id, source_uri, title, tags, refresh_interval_seconds,
                     enabled, next_refresh_at, last_checked_at, last_refreshed_at,
                     latest_artifact_id, latest_checksum, last_error, created_by,
                     created_at, updated_at"#,
    )
    .bind(company_id)
    .bind(&source_uri)
    .bind(&title)
    .bind(&tags)
    .bind(interval)
    .bind(&actor)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| db_error("insert watch", error))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "memory_source_watch_created",
        "memory_source_watch",
        &watch.id.to_string(),
        json!({
            "watch_id": watch.id,
            "source_uri": watch.source_uri,
            "refresh_interval_seconds": watch.refresh_interval_seconds,
        }),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| db_error("create commit", error))?;
    Ok((StatusCode::CREATED, Json(json!({"watch":watch}))))
}

async fn request_source_refresh(
    State(state): State<ConsoleState>,
    Path((company_id, watch_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
) -> Result<Json<Value>, ApiError> {
    let Some(pool) = state.company_db.as_ref() else {
        return Err(no_db());
    };
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_error("refresh transaction", error))?;
    let (actor, governance) =
        authorize_mutation_tx(&mut tx, company_id, &headers, &admission).await?;
    let updated: Option<Uuid> = sqlx::query_scalar(
        r#"UPDATE public.company_memory_source_watches
           SET next_refresh_at=now(), last_error=NULL, updated_at=now()
           WHERE company_id=$1 AND id=$2 AND enabled
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(watch_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| db_error("queue refresh", error))?;
    let Some(updated) = updated else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"active source watch not found"})),
        ));
    };
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "memory_source_refresh_requested",
        "memory_source_watch",
        &updated.to_string(),
        json!({"watch_id":updated}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| db_error("refresh commit", error))?;
    Ok(Json(json!({"ok":true,"watch_id":updated,"queued":true})))
}

async fn disable_source_watch(
    State(state): State<ConsoleState>,
    Path((company_id, watch_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
) -> Result<Json<Value>, ApiError> {
    let Some(pool) = state.company_db.as_ref() else {
        return Err(no_db());
    };
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_error("disable transaction", error))?;
    let (actor, governance) =
        authorize_mutation_tx(&mut tx, company_id, &headers, &admission).await?;
    let updated: Option<Uuid> = sqlx::query_scalar(
        r#"UPDATE public.company_memory_source_watches
           SET enabled=FALSE, updated_at=now()
           WHERE company_id=$1 AND id=$2 AND enabled
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(watch_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| db_error("disable watch", error))?;
    let Some(updated) = updated else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"active source watch not found"})),
        ));
    };
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "memory_source_watch_disabled",
        "memory_source_watch",
        &updated.to_string(),
        json!({"watch_id":updated}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| db_error("disable commit", error))?;
    Ok(Json(json!({"ok":true,"watch_id":updated,"enabled":false})))
}

pub fn start(pool: PgPool) -> Option<tokio::task::JoinHandle<()>> {
    if std::env::var("HSM_MEMORY_SOURCE_WATCHER").is_ok_and(|value| value.trim() == "0") {
        tracing::info!(
            target: "hsm.memory_source_watch",
            "source watcher disabled via HSM_MEMORY_SOURCE_WATCHER=0"
        );
        return None;
    }
    super::worker_supervisor::configure_supervision(
        WORKER_NAME,
        super::worker_supervisor::SupervisionPolicy::periodic(TICK_INTERVAL),
    );
    Some(super::worker_supervisor::spawn_supervised_loop(
        WORKER_NAME,
        move || {
            let pool = pool.clone();
            async move {
                loop {
                    match memory_source_watch_tick(&pool).await {
                        Ok(()) => super::worker_supervisor::heartbeat(WORKER_NAME),
                        Err(error) => {
                            super::worker_supervisor::tick_failed(
                                WORKER_NAME,
                                "memory_source_watch_tick_failed",
                            );
                            tracing::warn!(
                                target: "hsm.memory_source_watch",
                                "memory source watch tick failed: {error}"
                            );
                        }
                    }
                    super::worker_supervisor::wait_for_work(WORKER_NAME, TICK_INTERVAL).await;
                }
            }
        },
    ))
}

async fn memory_source_watch_tick(pool: &PgPool) -> Result<(), sqlx::Error> {
    let companies: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM companies ORDER BY id")
        .fetch_all(pool)
        .await?;
    let mut first_error = None;
    for company_id in companies {
        let watches = match claim_due_watches(pool, company_id).await {
            Ok(watches) => watches,
            Err(error) => {
                tracing::warn!(
                    target: "hsm.memory_source_watch",
                    %company_id,
                    "could not claim due source watches: {error}"
                );
                if first_error.is_none() {
                    first_error = Some(error);
                }
                continue;
            }
        };
        for watch in watches {
            if let Err(error) = refresh_watch(pool, &watch).await {
                tracing::warn!(
                    target: "hsm.memory_source_watch",
                    %company_id,
                    watch_id = %watch.id,
                    "source refresh failed: {error}"
                );
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
        }
    }
    first_error.map_or(Ok(()), Err)
}

async fn claim_due_watches(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<Vec<MemorySourceWatch>, sqlx::Error> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let watches: Vec<MemorySourceWatch> = sqlx::query_as(
        r#"SELECT id, company_id, source_uri, title, tags, refresh_interval_seconds, enabled,
                  next_refresh_at, last_checked_at, last_refreshed_at, latest_artifact_id,
                  latest_checksum, last_error, created_by, created_at, updated_at
           FROM public.company_memory_source_watches
           WHERE company_id=$1 AND enabled AND next_refresh_at <= now()
           ORDER BY next_refresh_at, id
           LIMIT $2
           FOR UPDATE SKIP LOCKED"#,
    )
    .bind(company_id)
    .bind(MAX_DUE_PER_COMPANY)
    .fetch_all(&mut *tx)
    .await?;
    for watch in &watches {
        sqlx::query(
            r#"UPDATE public.company_memory_source_watches
               SET next_refresh_at=now() + make_interval(secs => refresh_interval_seconds::double precision),
                   updated_at=now()
               WHERE company_id=$1 AND id=$2 AND enabled"#,
        )
        .bind(company_id)
        .bind(watch.id)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(watches)
}

async fn refresh_watch(pool: &PgPool, watch: &MemorySourceWatch) -> Result<(), sqlx::Error> {
    let (bytes, text) = match super::memory_engine::extract_text_from_web(&watch.source_uri).await {
        Ok(result) => result,
        Err(error) => {
            let message = super::work_package_governance::redact_secret_text(&error.to_string());
            record_watch_failure(pool, watch, &message).await?;
            return Err(sqlx::Error::Protocol(message));
        }
    };
    let checksum = super::memory_engine::bytes_checksum(&bytes);
    let size_bytes = i64::try_from(bytes.len()).unwrap_or(i64::MAX);
    let mut tx =
        company_os_core::database::begin_tenant_transaction(pool, watch.company_id).await?;
    let current: Option<(bool, Option<Uuid>, Option<String>)> = sqlx::query_as(
        r#"SELECT enabled, latest_artifact_id, latest_checksum
           FROM public.company_memory_source_watches
           WHERE company_id=$1 AND id=$2
           FOR UPDATE"#,
    )
    .bind(watch.company_id)
    .bind(watch.id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((enabled, parent_artifact_id, current_checksum)) = current else {
        tx.commit().await?;
        return Ok(());
    };
    if !enabled {
        tx.commit().await?;
        return Ok(());
    }
    if current_checksum.as_deref() == Some(checksum.as_str()) {
        sqlx::query(
            r#"UPDATE public.company_memory_source_watches
               SET last_checked_at=now(), last_error=NULL, updated_at=now()
               WHERE company_id=$1 AND id=$2"#,
        )
        .bind(watch.company_id)
        .bind(watch.id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        return Ok(());
    }
    let payload = super::memory_engine::watched_web_payload(
        watch.id,
        watch.source_uri.clone(),
        watch.title.clone(),
        watch.tags.clone(),
        parent_artifact_id,
        checksum.clone(),
        size_bytes,
        text,
    );
    let artifact =
        super::memory_engine::create_artifact_job_tx(&mut tx, watch.company_id, &payload).await?;
    let updated = sqlx::query(
        r#"UPDATE public.company_memory_source_watches
           SET latest_artifact_id=$3, latest_checksum=$4, last_checked_at=now(),
               last_refreshed_at=now(), last_error=NULL, updated_at=now()
           WHERE company_id=$1 AND id=$2 AND enabled"#,
    )
    .bind(watch.company_id)
    .bind(watch.id)
    .bind(artifact.id)
    .bind(&checksum)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() != 1 {
        return Err(sqlx::Error::Protocol(
            "source watch changed during refresh".to_string(),
        ));
    }
    sqlx::query(
        r#"INSERT INTO governance_events(
               company_id, actor, action, subject_type, subject_id, payload, origin
           ) VALUES($1, $2, 'memory_source_refreshed', 'memory_artifact', $3, $4, 'system')"#,
    )
    .bind(watch.company_id)
    .bind(WORKER_NAME)
    .bind(artifact.id.to_string())
    .bind(sqlx::types::Json(json!({
        "watch_id":watch.id,
        "artifact_id":artifact.id,
        "parent_artifact_id":parent_artifact_id,
        "checksum":checksum,
        "size_bytes":size_bytes,
    })))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    super::memory_engine::enqueue_artifact_processing(pool.clone(), artifact.id).await;
    Ok(())
}

async fn record_watch_failure(
    pool: &PgPool,
    watch: &MemorySourceWatch,
    message: &str,
) -> Result<(), sqlx::Error> {
    let mut tx =
        company_os_core::database::begin_tenant_transaction(pool, watch.company_id).await?;
    let safe_error = super::work_package_governance::redact_secret_text(message);
    sqlx::query(
        r#"UPDATE public.company_memory_source_watches
           SET last_checked_at=now(), last_error=$3, updated_at=now()
           WHERE company_id=$1 AND id=$2"#,
    )
    .bind(watch.company_id)
    .bind(watch.id)
    .bind(safe_error)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}
