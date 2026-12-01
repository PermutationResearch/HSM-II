//! `/workspace/models` API — credentials + connection test without editing `.env`.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::post,
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::console::ConsoleState;
use crate::llm::{LlmClient, LlmRequest, Message};

use super::agent_runtime;
use super::no_db;

#[derive(Debug, Deserialize)]
pub struct TestModelBody {
    pub provider_key: String,
    #[serde(default)]
    pub model: Option<String>,
}

#[derive(Debug, Serialize)]
struct ProviderStatus {
    id: String,
    available: bool,
    source: String,
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/models/status",
            axum::routing::get(get_models_status),
        )
        .route(
            "/api/company/companies/:company_id/models/test",
            post(post_test_model),
        )
}

async fn get_models_status(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let runtime = agent_runtime::agent_runtime_status_json();
    let mut providers: Vec<ProviderStatus> = Vec::new();
    if let Some(chain) = runtime
        .get("worker")
        .and_then(|w| w.get("llm_providers"))
        .and_then(|v| v.as_array())
    {
        for p in chain {
            if let Some(id) = p.as_str() {
                providers.push(ProviderStatus {
                    id: id.to_string(),
                    available: true,
                    source: "env".to_string(),
                });
            }
        }
    }

    let cred_rows: Vec<(String, String)> = sqlx::query_as(
        r#"SELECT provider_key, status FROM company_credentials WHERE company_id = $1 ORDER BY provider_key"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;

    let credentials: Vec<Value> = cred_rows
        .iter()
        .map(|(k, s)| json!({ "provider_key": k, "status": s }))
        .collect();

    Ok(Json(json!({
        "company_id": company_id,
        "runtime": runtime,
        "providers": providers,
        "credentials": credentials,
        "default_llm_model": runtime
            .get("worker")
            .and_then(|w| w.get("default_llm_model"))
            .cloned()
            .unwrap_or(Value::Null),
    })))
}

async fn post_test_model(
    State(_st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Json(body): Json<TestModelBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    // Connectivity diagnostic only: this endpoint does not create an
    // agent-run, worker receipt, or unattended task. `provider_key` is a
    // caller-supplied label; LlmClient uses the configured provider chain and
    // may fail over, so the response reports the provider family that actually
    // answered. Production execution is separately fail-closed on a
    // HostModelBinding.
    let _company_id = company_id;
    let provider = body.provider_key.trim().to_ascii_lowercase();
    if provider.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "provider_key required" })),
        ));
    }

    let model = body
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| {
            std::env::var("DEFAULT_LLM_MODEL").unwrap_or_else(|_| {
                crate::model_config::resolve_model_from_env(
                    crate::model_config::defaults::LOCAL_CHAT,
                )
            })
        });

    let client = LlmClient::new().map_err(|e| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    let request = LlmRequest {
        model: model.clone(),
        messages: vec![Message::user("Reply with exactly: ok")],
        temperature: 0.0,
        max_tokens: Some(16),
        ..Default::default()
    };

    let start = std::time::Instant::now();
    match client.chat(request).await {
        Ok(resp) => Ok(Json(json!({
            "ok": true,
            "provider_key": provider,
            "actual_provider_family": format!("{:?}", resp.provider).to_ascii_lowercase(),
            "model": resp.model,
            "latency_ms": start.elapsed().as_millis(),
            "preview": resp.content.chars().take(120).collect::<String>(),
        }))),
        Err(e) => Ok(Json(json!({
            "ok": false,
            "provider_key": provider,
            "model": model,
            "error": e.to_string(),
        }))),
    }
}

fn db_err(e: sqlx::Error) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": e.to_string() })),
    )
}
