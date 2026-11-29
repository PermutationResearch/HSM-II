use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::{DateTime, Utc};
use company_os_core::workspace_security::{
    assess_macos_sync, AuthenticatedMacosAcknowledgement, MacosHostEvent,
    MacosSyncAcknowledgementV1, MacosSyncStatus, MacosWorkspaceScope,
};
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use super::{auth, error, ingress::now_ms, ApiError, Config};
use crate::company_os::{db_err, http_ops, no_db};
use crate::console::ConsoleState;

const LIMIT: usize = 100;

pub(super) async fn read(
    State(state): State<ConsoleState>,
    Path(company): Path<Uuid>,
    headers: HeaderMap,
    Extension(config): Extension<Config>,
) -> Result<Json<Value>, ApiError> {
    if !config.enabled {
        return Err(error(
            StatusCode::SERVICE_UNAVAILABLE,
            "macos_host_transport_disabled",
        ));
    }
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company)
        .await
        .map_err(|e| db_err("Mac host status transaction", e))?;
    http_ops::require_company_member_read_principal_tx(&mut tx, company, &headers).await?;
    type AckRow = (Uuid, Uuid, Uuid, SqlxJson<Value>, DateTime<Utc>);
    let rows: Vec<AckRow> = sqlx::query_as(
        "SELECT workspace_id,host_id,credential_id,acknowledgement,received_at FROM (SELECT DISTINCT ON(workspace_id,host_id) id,workspace_id,host_id,credential_id,acknowledgement,received_at FROM company_macos_host_acknowledgements WHERE company_id=$1 ORDER BY workspace_id,host_id,received_at DESC,id DESC) heads ORDER BY received_at DESC,id DESC LIMIT 101"
    ).bind(company).fetch_all(&mut *tx).await.map_err(|e| db_err("Mac host acknowledgement status", e))?;
    let event_rows: Vec<(Uuid,Uuid,Uuid,SqlxJson<Value>,DateTime<Utc>)> = sqlx::query_as(
        "SELECT workspace_id,host_id,credential_id,event,received_at FROM company_macos_host_events WHERE company_id=$1 AND event->'observation'->>'kind' IN ('collector_heartbeat','policy_cached','observation_gap') ORDER BY received_at DESC,id DESC LIMIT 101"
    ).bind(company).fetch_all(&mut *tx).await.map_err(|e| db_err("Mac host observation status", e))?;
    let truncated = rows.len() > LIMIT || event_rows.len() > LIMIT;
    let mut acks = Vec::new();
    let mut statuses = Vec::new();
    let stamp = now_ms()?;
    for (workspace, host, credential, SqlxJson(body), received) in rows.into_iter().take(LIMIT) {
        let scope: MacosWorkspaceScope = serde_json::from_value(
            json!({"company_id":company,"workspace_id":workspace,"host_id":host}),
        )
        .map_err(|e| db_err("stored Mac host acknowledgement scope", e))?;
        let ack: MacosSyncAcknowledgementV1 = serde_json::from_value(body)
            .map_err(|e| db_err("stored Mac host acknowledgement", e))?;
        let received_ms = u64::try_from(received.timestamp_millis())
            .map_err(|e| db_err("stored Mac host receipt time", e))?;
        let authenticated = AuthenticatedMacosAcknowledgement::from_authenticated_host(
            ack.clone(),
            &scope,
            received_ms,
        )
        .map_err(|e| db_err("stored Mac host acknowledgement identity", e))?;
        let active = auth::active(&mut tx, company, credential).await?;
        let desired = auth::desired(&mut tx, &scope).await?;
        let status = if !active {
            MacosSyncStatus::NotConnected
        } else if let Some(policy) = desired {
            assess_macos_sync(&policy, Some(&authenticated), stamp)
                .map_err(|e| db_err("Mac host reported status", e))?
        } else {
            MacosSyncStatus::Mismatch
        };
        statuses.push(status);
        acks.push(json!({"workspaceId":workspace,"hostId":host,"credentialId":credential,"credentialActive":active,
            "revisionId":ack.revision_id(),"policyDigest":ack.policy_digest(),"pins":ack.pins(),
            "reportedAtMs":ack.reported_at_ms(),"receivedAt":received,"status":status}));
    }
    let status = [
        MacosSyncStatus::Mismatch,
        MacosSyncStatus::Stale,
        MacosSyncStatus::Reported,
    ]
    .into_iter()
    .find(|candidate| statuses.contains(candidate))
    .unwrap_or(MacosSyncStatus::NotConnected);
    let mut events = Vec::new();
    for (workspace, host, credential, SqlxJson(body), received) in
        event_rows.into_iter().take(LIMIT)
    {
        let event: MacosHostEvent =
            serde_json::from_value(body).map_err(|e| db_err("stored Mac host event", e))?;
        let active = auth::active(&mut tx, company, credential).await?;
        events.push(json!({"eventId":event.event_id,"workspaceId":workspace,"hostId":host,"credentialId":credential,
            "credentialActive":active,"observedAtMs":event.observed_at_ms,"receivedAt":received,
            "observation":event.observation,"source":"authenticated_host_report"}));
    }
    tx.rollback()
        .await
        .map_err(|e| db_err("close Mac host status transaction", e))?;
    Ok(Json(
        json!({"schema":"company_os.macos_workspace_host_status.v1","companyId":company,
        "runtimeIntegration":"blocked","activationAvailable":false,
        "sync":{"status":status,"acks":acks},
        "telemetry":{"status":if events.is_empty(){"not_connected"}else{"host_reports_only"},"events":events},
        "completeness":{"limit":LIMIT,"acksReturned":acks.len(),"eventsReturned":events.len(),"truncated":truncated}}),
    ))
}
