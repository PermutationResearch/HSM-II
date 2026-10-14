//! First-class Company OS bridge to a GEPA/DSPy optimizer service.
//!
//! The optimizer remains optional and Python-native. Company OS owns the API
//! boundary, tenant/task metadata, timeout, and failure shape.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::post,
    Json, Router,
};
use hsm_api_contract::{OptimizeRequest, OptimizeResponse};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{no_db, verify_company};

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/gepa/optimize",
            post(optimize_gepa),
        )
        .route(
            "/api/company/companies/:company_id/optimizers/:optimizer_id/optimize",
            post(optimize_with_provider),
        )
}

#[derive(Debug, Deserialize)]
pub struct GepaOptimizeBody {
    #[serde(default)]
    pub task_id: Option<Uuid>,
    #[serde(default)]
    pub run_id: Option<Uuid>,
    #[serde(default)]
    pub trainset: Value,
    #[serde(default)]
    pub candidate: Value,
    #[serde(default)]
    pub rubric: Option<String>,
    #[serde(default)]
    pub snapshot_ids: Vec<Uuid>,
    #[serde(default)]
    pub metadata: Value,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

fn gepa_service_url() -> Option<String> {
    std::env::var("HSM_GEPA_SERVICE_URL")
        .ok()
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
}

/// Neutral optimizer capability entrypoint. The provider name selects an
/// admitted adapter; the request and response stay provider-independent.
async fn optimize_with_provider(
    State(st): State<ConsoleState>,
    Path((company_id, optimizer_id)): Path<(Uuid, String)>,
    Json(request): Json<OptimizeRequest>,
) -> Result<Json<OptimizeResponse>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;

    request.validate().map_err(|error| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "invalid optimizer request",
                "detail": error.to_string(),
            })),
        )
    })?;

    if optimizer_id != "gepa" {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({
                "error": "optimizer provider is not configured",
                "optimizer_id": optimizer_id,
                "available": ["gepa"],
            })),
        ));
    }

    let Some(base) = gepa_service_url() else {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "error": "GEPA optimizer plugin is not configured",
                "set": "HSM_GEPA_SERVICE_URL",
                "local_fallback": "Use skills/gepa-optimize-anything/scripts/run_local.py for offline optimization."
            })),
        ));
    };

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_millis(
            request.constraints.timeout_ms,
        ))
        .build()
        .map_err(|error| internal_msg(format!("GEPA client: {error}")))?;
    let url = format!("{base}/optimize");
    let mut outbound = client
        .post(&url)
        .header("x-hsm-company-id", company_id.to_string())
        .header("x-hsm-optimizer-id", "hsm.optimizer.gepa")
        .json(&request);
    if let Ok(token) = std::env::var("HSM_GEPA_SERVICE_TOKEN") {
        let token = token.trim();
        if !token.is_empty() {
            outbound = outbound.bearer_auth(token);
        }
    }
    let remote = outbound
        .send()
        .await
        .map_err(|error| internal_msg(format!("GEPA request failed: {error}")))?;
    let status = remote.status();
    let text = remote.text().await.unwrap_or_default();
    if !status.is_success() {
        let parsed =
            serde_json::from_str::<Value>(&text).unwrap_or_else(|_| json!({ "text": text }));
        return Err((
            StatusCode::BAD_GATEWAY,
            Json(json!({
                "error": "GEPA optimizer plugin returned non-success",
                "status": status.as_u16(),
                "response": parsed,
            })),
        ));
    }

    let response = serde_json::from_str::<OptimizeResponse>(&text).map_err(|error| {
        (
            StatusCode::BAD_GATEWAY,
            Json(json!({
                "error": "GEPA optimizer plugin returned an incompatible response",
                "detail": error.to_string(),
            })),
        )
    })?;
    response.validate_against(&request).map_err(|error| {
        (
            StatusCode::BAD_GATEWAY,
            Json(json!({
                "error": "GEPA optimizer plugin violated the optimization contract",
                "detail": error.to_string(),
            })),
        )
    })?;
    if response.optimizer.id != "hsm.optimizer.gepa" {
        return Err((
            StatusCode::BAD_GATEWAY,
            Json(json!({
                "error": "optimizer identity mismatch",
                "expected": "hsm.optimizer.gepa",
                "actual": response.optimizer.id,
            })),
        ));
    }

    Ok(Json(response))
}

async fn optimize_gepa(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Json(body): Json<GepaOptimizeBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;

    let Some(base) = gepa_service_url() else {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "error": "GEPA service not configured",
                "set": "HSM_GEPA_SERVICE_URL",
                "local_fallback": "Use hsm_gepa or scripts/meta-harness/gepa_task_prompt_optimizer.py for offline optimization."
            })),
        ));
    };

    let timeout_ms = body.timeout_ms.unwrap_or(60_000).clamp(1_000, 600_000);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_millis(timeout_ms))
        .build()
        .map_err(|e| internal_msg(format!("GEPA client: {e}")))?;
    let payload = json!({
        "schema": "hsm.company_os.gepa.optimize_request.v1",
        "company_id": company_id,
        "task_id": body.task_id,
        "run_id": body.run_id,
        "trainset": body.trainset,
        "candidate": body.candidate,
        "rubric": body.rubric,
        "snapshot_ids": body.snapshot_ids,
        "metadata": body.metadata,
    });
    let url = format!("{base}/optimize");
    let mut req = client.post(&url).json(&payload);
    if let Ok(token) = std::env::var("HSM_GEPA_SERVICE_TOKEN") {
        let token = token.trim();
        if !token.is_empty() {
            req = req.bearer_auth(token);
        }
    }
    let resp = req
        .send()
        .await
        .map_err(|e| internal_msg(format!("GEPA request failed: {e}")))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    let parsed = serde_json::from_str::<Value>(&text).unwrap_or_else(|_| json!({ "text": text }));
    if !status.is_success() {
        return Err((
            StatusCode::BAD_GATEWAY,
            Json(json!({
                "error": "GEPA service returned non-success",
                "status": status.as_u16(),
                "response": parsed,
            })),
        ));
    }
    Ok(Json(json!({
        "schema": "hsm.company_os.gepa.optimize_response.v1",
        "company_id": company_id,
        "optimizer": "gepa_service",
        "response": parsed,
        "terminal_outcome": "success",
    })))
}

fn internal_msg(msg: String) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": msg })),
    )
}
