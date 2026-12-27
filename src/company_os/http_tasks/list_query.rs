use axum::{http::StatusCode, Json};
use serde::Deserialize;
use serde_json::json;

use super::ApiError;

#[derive(Deserialize, Default)]
pub(super) struct ListTasksQuery {
    #[serde(default)]
    pub(super) state: Option<String>,
    #[serde(default)]
    pub(super) agent: Option<String>,
    #[serde(default)]
    pub(super) limit: Option<i64>,
    #[serde(default)]
    pub(super) offset: Option<i64>,
}

pub(super) fn normalize_list_tasks_query(
    query: ListTasksQuery,
) -> Result<(Option<String>, Option<String>, i64, i64), ApiError> {
    let state = query
        .state
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    if state.as_deref().is_some_and(|state| {
        !matches!(
            state,
            "open"
                | "in_progress"
                | "blocked"
                | "waiting_admin"
                | "close_pending"
                | "done"
                | "closed"
                | "cancelled"
        )
    }) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"unknown task state filter","state":state})),
        ));
    }
    let agent = query
        .agent
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    if agent
        .as_ref()
        .is_some_and(|value| value.len() > 256 || value.chars().any(char::is_control))
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"agent filter exceeds identity bounds"})),
        ));
    }
    let limit = query.limit.unwrap_or(500);
    if !(1..=500).contains(&limit) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"limit must be between 1 and 500"})),
        ));
    }
    let offset = query.offset.unwrap_or(0);
    if !(0..=100_000).contains(&offset) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"offset must be between 0 and 100000"})),
        ));
    }
    Ok((state, agent, limit, offset))
}
