use axum::{
    extract::{rejection::JsonRejection, Extension, Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::{DateTime, Utc};
use company_os_core::workspace_security::{
    assess_macos_sync, AuthenticatedMacosAcknowledgement, MacosHostEventsV1,
    MacosSyncAcknowledgementV1, ObjectId,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use super::{auth, error, refused, ApiError, Config};
use crate::company_os::{db_err, work_package_governance};
use crate::console::ConsoleState;

pub(super) fn now_ms() -> Result<u64, ApiError> {
    u64::try_from(Utc::now().timestamp_millis()).map_err(|_| {
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "macos_host_clock_invalid",
        )
    })
}

pub(super) fn enabled(config: Config) -> Result<(), ApiError> {
    if config.enabled {
        Ok(())
    } else {
        Err(error(
            StatusCode::SERVICE_UNAVAILABLE,
            "macos_host_transport_disabled",
        ))
    }
}

pub(super) async fn policy(
    State(state): State<ConsoleState>,
    Path((company, host)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(config): Extension<Config>,
) -> Result<Json<Value>, ApiError> {
    enabled(config)?;
    let (mut tx, credential) = auth::authenticate(&state, company, host, &headers).await?;
    let policy = auth::desired(&mut tx, &credential.scope).await?;
    let digest = policy
        .as_ref()
        .map(|p| p.digest())
        .transpose()
        .map_err(|e| db_err("Mac host policy digest", e))?;
    tx.commit()
        .await
        .map_err(|e| db_err("close Mac host policy read", e))?;
    Ok(Json(
        json!({"schema":"company_os.macos_workspace_host_policy.v1","scope":credential.scope,
        "credentialId":credential.id,"policy":policy,"policyDigest":digest,
        "runtimeIntegration":"blocked","activationAvailable":false}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Acknowledgement {
    request_id: ObjectId,
    acknowledgement: MacosSyncAcknowledgementV1,
}

pub(super) async fn acknowledge(
    State(state): State<ConsoleState>,
    Path((company, host)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(config): Extension<Config>,
    request: Result<Json<Acknowledgement>, JsonRejection>,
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
    if body.acknowledgement.scope() != &credential.scope {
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
    let received = Utc::now();
    let received_ms = u64::try_from(received.timestamp_millis())
        .map_err(|e| db_err("Mac host receipt clock", e))?;
    if AuthenticatedMacosAcknowledgement::from_authenticated_host(
        body.acknowledgement.clone(),
        &credential.scope,
        received_ms,
    )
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
    let Some(policy) = auth::desired(&mut tx, &credential.scope).await? else {
        drop(tx);
        return Err(refused(
            &state,
            company,
            &credential.actor(),
            StatusCode::CONFLICT,
            "macos_host_policy_missing",
        )
        .await);
    };
    let encoded = serde_json::to_value(&body.acknowledgement)
        .map_err(|e| db_err("Mac host acknowledgement encoding", e))?;
    let hash = work_package_governance::hash_principal_token(
        &serde_json::to_string(&body.acknowledgement)
            .map_err(|e| db_err("Mac host acknowledgement digest", e))?,
    );
    let inserted: Option<DateTime<Utc>> = sqlx::query_scalar(
        "INSERT INTO company_macos_host_acknowledgements(company_id,workspace_id,host_id,credential_id,request_id,body_digest,acknowledgement,received_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT(company_id,credential_id,request_id) DO NOTHING RETURNING received_at"
    ).bind(company).bind(credential.workspace()).bind(host).bind(credential.id).bind(body.request_id.as_uuid())
        .bind(&hash).bind(SqlxJson(encoded)).bind(received).fetch_optional(&mut *tx).await.map_err(|e| db_err("append Mac host acknowledgement", e))?;
    let received_at = match inserted {
        Some(v) => v,
        None => {
            let (previous, stamp): (String, DateTime<Utc>) = sqlx::query_as("SELECT body_digest,received_at FROM company_macos_host_acknowledgements WHERE company_id=$1 AND credential_id=$2 AND request_id=$3")
                .bind(company).bind(credential.id).bind(body.request_id.as_uuid()).fetch_one(&mut *tx).await.map_err(|e| db_err("Mac host acknowledgement replay", e))?;
            if previous != hash {
                drop(tx);
                return Err(refused(
                    &state,
                    company,
                    &credential.actor(),
                    StatusCode::CONFLICT,
                    "macos_host_ack_conflict",
                )
                .await);
            }
            stamp
        }
    };
    let stamp = u64::try_from(received_at.timestamp_millis())
        .map_err(|e| db_err("Mac host acknowledgement receipt time", e))?;
    let authenticated = AuthenticatedMacosAcknowledgement::from_authenticated_host(
        body.acknowledgement,
        &credential.scope,
        stamp,
    )
    .map_err(|e| db_err("stored Mac host acknowledgement", e))?;
    let status = assess_macos_sync(&policy, Some(&authenticated), now_ms()?)
        .map_err(|e| db_err("Mac host sync assessment", e))?;
    tx.commit()
        .await
        .map_err(|e| db_err("commit Mac host acknowledgement", e))?;
    Ok(Json(
        json!({"requestId":body.request_id,"status":status,"receivedAt":received_at,
        "credentialId":credential.id,"runtimeIntegration":"blocked","activationAvailable":false}),
    ))
}

pub(super) async fn telemetry(
    State(state): State<ConsoleState>,
    Path((company, host)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(config): Extension<Config>,
    request: Result<Json<MacosHostEventsV1>, JsonRejection>,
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
