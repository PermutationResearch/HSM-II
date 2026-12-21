//! Refusal evidence at the bound-MCP HTTP choke boundary, after validation rollback.

use super::{issuance_matches_claims, sha256_digest, RunCapabilityClaims};
use axum::http::{HeaderMap, Method, StatusCode};
use hsm_agent_runtime::RuntimeSurface;
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, Row};
use uuid::Uuid;

use crate::console::ConsoleState;

fn field<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get(name)?
        .to_str()
        .ok()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

async fn issued_identity(
    state: &ConsoleState,
    headers: &HeaderMap,
) -> Result<Option<RunCapabilityClaims>, sqlx::Error> {
    let Some(payload) =
        field(headers, super::RUN_CAPABILITY_GRANT_HEADER).filter(|s| s.len() <= 65_536)
    else {
        return Ok(None);
    };
    let Some(signature) =
        field(headers, super::RUN_CAPABILITY_SIGNATURE_HEADER).filter(|s| s.len() <= 256)
    else {
        return Ok(None);
    };
    let Ok(claims) =
        super::verify_encoded_run_capability_grant_signature_from_environment(payload, signature)
    else {
        return Ok(None);
    };
    if claims.delegable {
        return Ok(None);
    }
    let Some(pool) = state.company_db.as_ref() else {
        return Ok(None);
    };
    let mut tx =
        company_os_core::database::begin_tenant_transaction(pool, claims.company_id).await?;
    let row = sqlx::query(
        r#"SELECT run.task_id, issued.payload
           FROM agent_runs run
           JOIN governance_events issued
             ON issued.company_id=run.company_id
            AND issued.action='run_capability_grant_issued'
            AND issued.subject_type='agent_run' AND issued.subject_id=run.id::text
            AND issued.origin='system' AND issued.payload->>'grant_id'=$3
           WHERE run.company_id=$1 AND run.id=$2
           ORDER BY issued.created_at DESC,issued.id DESC LIMIT 1"#,
    )
    .bind(claims.company_id)
    .bind(claims.run_id)
    .bind(claims.grant_id.to_string())
    .fetch_optional(&mut *tx)
    .await?;
    let matches = row.is_some_and(|row| {
        let task_id: Option<Uuid> = row.get("task_id");
        let issuance: SqlxJson<Value> = row.get("payload");
        task_id == claims.task_id
            && issuance_matches_claims(&issuance.0, &claims)
            && [
                ("parent_run_id", claims.parent_run_id.map(|id| json!(id))),
                ("root_run_id", claims.root_run_id.map(|id| json!(id))),
                ("spawn_id", claims.spawn_id.map(|id| json!(id))),
                (
                    "subagent_role",
                    claims.subagent_role.as_ref().map(|role| json!(role)),
                ),
            ]
            .into_iter()
            .all(|(key, value)| {
                issuance.0.get(key).filter(|recorded| !recorded.is_null()) == value.as_ref()
            })
    });
    // No evidence is written into the validator's rollback-prone transaction.
    tx.rollback().await?;
    Ok(matches.then_some(claims))
}

pub(crate) async fn record_bound_mcp_refusal(
    state: &ConsoleState,
    headers: &HeaderMap,
    method: &Method,
    path: &str,
    status: StatusCode,
    body: &Value,
) {
    if !status.is_client_error() {
        return;
    }
    let Some(code) = body
        .get("error")
        .and_then(Value::as_str)
        .filter(|s| s.starts_with("run_capability_"))
    else {
        return;
    };
    let claims = match issued_identity(state, headers).await {
        Ok(Some(claims)) => claims,
        Ok(None) => return, // Unsigned, unissued or contradictory identity cannot mint attributed evidence.
        Err(_) => {
            tracing::warn!("bound MCP refusal identity lookup failed; preserving original refusal");
            return;
        }
    };
    let action_id =
        field(headers, super::RUN_ACTION_ID_HEADER).and_then(|s| Uuid::parse_str(s).ok());
    let method = if [
        Method::GET,
        Method::POST,
        Method::PUT,
        Method::PATCH,
        Method::DELETE,
        Method::HEAD,
        Method::OPTIONS,
        Method::CONNECT,
        Method::TRACE,
    ]
    .contains(method)
    {
        method.as_str()
    } else {
        "OTHER"
    };
    let detail = json!({
        "error": code, "code": code,
        "run_id": claims.run_id, "grant_id": claims.grant_id, "action_id": action_id,
        "method": method, "route_digest": sha256_digest(path),
        "tool_digest": field(headers, super::RUN_TOOL_NAME_HEADER).map(sha256_digest),
    });
    if let Some(task_id) = claims.task_id {
        super::super::http_worker::record_dispatch_refusal(
            state,
            claims.company_id,
            task_id,
            Some(claims.principal),
            RuntimeSurface::ProtocolAdapter,
            status,
            &detail,
            None,
        )
        .await;
    } else {
        super::super::http_worker::record_governance_refusal(
            state,
            claims.company_id,
            &claims.principal,
            "run_capability_action_refused",
            "agent_run",
            claims.run_id.to_string(),
            status,
            &detail,
        )
        .await;
    }
}
