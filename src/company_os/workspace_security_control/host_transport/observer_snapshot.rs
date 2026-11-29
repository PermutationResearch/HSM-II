//! Separate observer projection; legacy host v1 readers keep their closed vocabulary.
use axum::{
    extract::{Extension, Path, State},
    http::HeaderMap,
    Json,
};
use chrono::{DateTime, Utc};
use company_os_core::workspace_security::{
    assess_macos_observer_status, MacosObserverEvent, MacosObserverObservation,
};
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use super::{
    auth,
    ingress::{enabled, now_ms},
    ApiError, Config,
};
use crate::company_os::{db_err, http_ops, no_db};
use crate::console::ConsoleState;

const LIMIT: usize = 100;
type EventRow = (Uuid, Uuid, Uuid, SqlxJson<Value>, DateTime<Utc>);

pub(super) async fn read(
    State(state): State<ConsoleState>,
    Path(company): Path<Uuid>,
    headers: HeaderMap,
    Extension(config): Extension<Config>,
) -> Result<Json<Value>, ApiError> {
    enabled(config)?;
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company)
        .await
        .map_err(|e| db_err("Mac observer status transaction", e))?;
    http_ops::require_company_member_read_principal_tx(&mut tx, company, &headers).await?;
    // Latest source reports are selected independently of the bounded event history.
    let source_rows: Vec<EventRow> = sqlx::query_as(
        "SELECT workspace_id,host_id,credential_id,event,received_at FROM (SELECT DISTINCT ON(workspace_id,host_id,event->'observation'->>'source') id,workspace_id,host_id,credential_id,event,received_at FROM company_macos_host_events WHERE company_id=$1 AND event->'observation'->>'kind'='observer_status' ORDER BY workspace_id,host_id,event->'observation'->>'source',received_at DESC,id DESC) heads ORDER BY received_at DESC,id DESC LIMIT 101"
    ).bind(company).fetch_all(&mut *tx).await.map_err(|e| db_err("Mac observer source status", e))?;
    let event_rows: Vec<EventRow> = sqlx::query_as(
        "SELECT workspace_id,host_id,credential_id,event,received_at FROM company_macos_host_events WHERE company_id=$1 AND event->'observation'->>'kind' IN ('owned_process_lifecycle','proxy_decision','observer_status') ORDER BY received_at DESC,id DESC LIMIT 101"
    ).bind(company).fetch_all(&mut *tx).await.map_err(|e| db_err("Mac observer event status", e))?;
    let source_states_truncated = source_rows.len() > LIMIT;
    let events_truncated = event_rows.len() > LIMIT;
    let now = now_ms()?;
    let mut sources = Vec::new();
    for (workspace, host, credential, SqlxJson(body), received) in
        source_rows.into_iter().take(LIMIT)
    {
        let event: MacosObserverEvent =
            serde_json::from_value(body).map_err(|e| db_err("stored Mac observer source", e))?;
        let MacosObserverObservation::ObserverStatus {
            observer_id,
            source,
            state,
            reason,
        } = event.observation
        else {
            return Err(db_err(
                "stored Mac observer source kind",
                "invalid source observation",
            ));
        };
        let active = auth::active(&mut tx, company, credential).await?;
        let received_ms = u64::try_from(received.timestamp_millis())
            .map_err(|e| db_err("stored Mac observer receipt time", e))?;
        let status =
            assess_macos_observer_status(state, active, event.observed_at_ms, received_ms, now);
        sources.push(json!({"workspaceId":workspace,"hostId":host,"credentialId":credential,
            "credentialActive":active,"observerId":observer_id,"observerSource":source,
            "reportedState":state,"status":status,"reason":reason,"observedAtMs":event.observed_at_ms,
            "receivedAt":received,"source":"authenticated_host_report"}));
    }
    let mut events = Vec::new();
    for (workspace, host, credential, SqlxJson(body), received) in
        event_rows.into_iter().take(LIMIT)
    {
        let event: MacosObserverEvent =
            serde_json::from_value(body).map_err(|e| db_err("stored Mac observer event", e))?;
        let active = auth::active(&mut tx, company, credential).await?;
        events.push(json!({"eventId":event.event_id,"workspaceId":workspace,"hostId":host,
            "credentialId":credential,"credentialActive":active,"observedAtMs":event.observed_at_ms,
            "receivedAt":received,"source":"authenticated_host_report","observation":event.observation}));
    }
    tx.rollback()
        .await
        .map_err(|e| db_err("close Mac observer status transaction", e))?;
    Ok(Json(
        json!({"schema":"company_os.macos_workspace_host_observer_status.v1",
        "companyId":company,"runtimeIntegration":"blocked","activationAvailable":false,
        "sources":sources,"events":events,"completeness":{"limit":LIMIT,
        "sourceStatesReturned":sources.len(),"eventsReturned":events.len(),
        "sourceStatesTruncated":source_states_truncated,"eventsTruncated":events_truncated}}),
    ))
}
