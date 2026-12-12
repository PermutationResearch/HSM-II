//! Episode-rooted interpretation and inert system-change handoff.

mod handlers;
pub(crate) mod model;
mod store;

use axum::{http::StatusCode, routing::get, Json, Router};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::console::ConsoleState;

type HttpError = (StatusCode, Json<Value>);

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/decision-episodes/:episode_id/curations",
            get(handlers::list_episode).post(handlers::create),
        )
        .route(
            "/api/company/companies/:company_id/decision-curations",
            get(handlers::list_company),
        )
        .route(
            "/api/company/companies/:company_id/decision-curations/:curation_id",
            get(handlers::get),
        )
        .route(
            "/api/company/companies/:company_id/decision-curations/:curation_id/review",
            axum::routing::post(handlers::review),
        )
        .route(
            "/api/company/companies/:company_id/decision-curations/:curation_id/promote",
            axum::routing::post(handlers::promote),
        )
}

fn refusal(code: &str, status: StatusCode, message: &str) -> HttpError {
    (
        status,
        Json(json!({"error":message,"code":code,"reason_code":code})),
    )
}

fn identity(value: &str) -> Result<Uuid, HttpError> {
    Uuid::parse_str(value).map_err(|_| {
        refusal(
            "invalid_curation_identity",
            StatusCode::BAD_REQUEST,
            "an exact company and source identity is required",
        )
    })
}

fn known_path(path: &str) -> Option<(Uuid, Option<Uuid>, Option<Uuid>)> {
    let parts: Vec<_> = path.trim_start_matches('/').split('/').collect();
    if parts.len() < 5 || parts[..3] != ["api", "company", "companies"] {
        return None;
    }
    let company = parts[3].parse().ok()?;
    match &parts[4..] {
        ["decision-curations"] => Some((company, None, None)),
        ["decision-curations", id] => Some((company, None, id.parse().ok())),
        ["decision-curations", id, "review" | "promote"] => Some((company, None, id.parse().ok())),
        ["decision-episodes", id, "curations"] => Some((company, id.parse().ok(), None)),
        _ => None,
    }
}

pub(super) async fn record_admission_refusal(
    state: &ConsoleState,
    path: &str,
    status: StatusCode,
    body: &Value,
) {
    let Some((company, episode, curation)) = known_path(path) else {
        return;
    };
    record_refusal(
        state,
        company,
        episode,
        curation,
        "unauthenticated",
        status,
        body,
    )
    .await;
}

async fn record_refusal(
    state: &ConsoleState,
    company_id: Uuid,
    episode_id: Option<Uuid>,
    curation_id: Option<Uuid>,
    actor: &str,
    status: StatusCode,
    body: &Value,
) {
    if !status.is_client_error() {
        return;
    }
    let task = if let Some(pool) = state.company_db.as_ref() {
        if let Ok(mut tx) =
            company_os_core::database::begin_read_only_tenant_transaction(pool, company_id).await
        {
            let task = sqlx::query_scalar::<_, Option<Uuid>>(
                r#"SELECT episode.task_id FROM company_decision_episodes episode
                   WHERE episode.company_id=$1 AND (
                       episode.id=$2 OR episode.id=(
                           SELECT episode_id FROM company_decision_curations
                            WHERE company_id=$1 AND id=$3)) LIMIT 1"#,
            )
            .bind(company_id)
            .bind(episode_id)
            .bind(curation_id)
            .fetch_optional(&mut *tx)
            .await
            .ok()
            .flatten()
            .flatten();
            let _ = tx.commit().await;
            task
        } else {
            None
        }
    } else {
        None
    };
    if let Some(task_id) = task {
        super::http_worker::record_dispatch_refusal(
            state,
            company_id,
            task_id,
            Some(actor.to_string()),
            hsm_agent_runtime::RuntimeSurface::Console,
            status,
            body,
            Some(json!({"operation":"decision_curation"})),
        )
        .await;
    } else {
        super::http_worker::record_governance_refusal(
            state,
            company_id,
            actor,
            "company_mutation_refused",
            "decision_curation",
            curation_id
                .or(episode_id)
                .map(|id| id.to_string())
                .unwrap_or_default(),
            status,
            body,
        )
        .await;
    }
}

async fn receipt<T>(
    state: &ConsoleState,
    company: &str,
    episode: Option<&str>,
    curation: Option<&str>,
    actor: &str,
    result: &Result<T, HttpError>,
) {
    if let (Ok(company), Err((status, Json(body)))) = (Uuid::parse_str(company), result) {
        record_refusal(
            state,
            company,
            episode.and_then(|id| id.parse().ok()),
            curation.and_then(|id| id.parse().ok()),
            actor,
            *status,
            body,
        )
        .await;
    }
}
