//! Authenticated observer metadata ingress; no runtime activation.
use axum::{
    extract::{rejection::JsonRejection, Extension, Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use company_os_core::workspace_security::MacosObserverEventsV1;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use super::{
    auth,
    ingress::{enabled, now_ms},
    refused, ApiError, Config,
};
use crate::company_os::{db_err, work_package_governance};
use crate::console::ConsoleState;

pub(super) async fn ingest(
    State(state): State<ConsoleState>,
    Path((company, host)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(config): Extension<Config>,
    request: Result<Json<MacosObserverEventsV1>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    enabled(config)?;
    let (mut tx, credential) = auth::authenticate(&state, company, host, &headers).await?;
    let body = match request {
        Ok(Json(v)) => v,
        _ => {
            drop(tx);
            return Err(refused(
                &state,
                company,
                &credential.actor(),
                StatusCode::BAD_REQUEST,
                "macos_host_request_invalid",
            )
            .await);
        }
    };
    if body.scope() != &credential.scope {
        drop(tx);
        return Err(refused(
            &state,
            company,
            &credential.actor(),
            StatusCode::FORBIDDEN,
            "macos_host_scope_mismatch",
        )
        .await);
    }
    if body
        .validate_authenticated(&credential.scope, now_ms()?)
        .is_err()
    {
        drop(tx);
        return Err(refused(
            &state,
            company,
            &credential.actor(),
            StatusCode::BAD_REQUEST,
            "macos_host_request_invalid",
        )
        .await);
    }
    let mut accepted = 0;
    let mut replayed = 0;
    for event in body.events() {
        let encoded =
            serde_json::to_value(event).map_err(|e| db_err("Mac host observation encoding", e))?;
        let hash = work_package_governance::hash_principal_token(
            &serde_json::to_string(event).map_err(|e| db_err("Mac host observation digest", e))?,
        );
        let inserted = sqlx::query("INSERT INTO company_macos_host_events(company_id,workspace_id,host_id,credential_id,event_id,body_digest,event) VALUES($1,$2,$3,$4,$5,$6,$7) ON CONFLICT(company_id,workspace_id,host_id,event_id) DO NOTHING")
            .bind(company).bind(credential.workspace()).bind(host).bind(credential.id).bind(event.event_id.as_uuid())
            .bind(&hash).bind(SqlxJson(encoded)).execute(&mut *tx).await.map_err(|e| db_err("append Mac host observation", e))?;
        if inserted.rows_affected() == 1 {
            accepted += 1;
        } else {
            let previous: String = sqlx::query_scalar("SELECT body_digest FROM company_macos_host_events WHERE company_id=$1 AND workspace_id=$2 AND host_id=$3 AND event_id=$4")
                .bind(company).bind(credential.workspace()).bind(host).bind(event.event_id.as_uuid())
                .fetch_one(&mut *tx).await.map_err(|e| db_err("Mac host observation replay", e))?;
            if previous != hash {
                drop(tx);
                return Err(refused(
                    &state,
                    company,
                    &credential.actor(),
                    StatusCode::CONFLICT,
                    "macos_host_event_conflict",
                )
                .await);
            }
            replayed += 1;
        }
    }
    tx.commit()
        .await
        .map_err(|e| db_err("commit Mac host observations", e))?;
    Ok(Json(
        json!({"accepted":accepted,"replayed":replayed,"runtimeIntegration":"blocked","activationAvailable":false}),
    ))
}
