//! Agent execution runs (`agent_runs`) and inline feedback (`run_feedback_events`), with optional promotion to `tasks`.

use axum::{
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use sqlx::FromRow;
use std::collections::HashMap;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::next_task_display_number_tx;
use super::no_db;
use super::run_capability_grant::{
    issue_task_capability_grant_from_environment, RunCapabilityGrantRequest,
    SignedRunCapabilityGrant,
};
use super::run_status::RunStatus;

use super::host_model_binding::{
    binding_matches_run, HostModelBinding, HOST_MODEL_BINDING_META_KEY,
};
use super::normalize_capability_refs;
use super::self_improvement;
use super::work_package_governance::{redact_text, redact_value};
use super::workspace_attachment_paths_json;
use super::TaskRow;
use company_os_core::run_failure::{self, RunFailure, FAILURE_META_KEY};
pub(super) mod feedback_learning;
mod world_builder_capability;

/// Route a failed run to the papercut ledger once its settlement committed.
/// Best effort: the run row already carries `meta.failure`, so a ledger error
/// is logged instead of failing the settlement that succeeded.
#[allow(clippy::too_many_arguments)]
async fn route_run_failure_to_papercuts(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    run_id: Uuid,
    task_id: Option<Uuid>,
    external_system: &str,
    status: &str,
    failure: &RunFailure,
    actor: &str,
) {
    let draft = failure.papercut(external_system, status);
    if let Err(error) = super::papercuts::record_run_failure_papercut(
        pool, company_id, run_id, task_id, &draft, actor,
    )
    .await
    {
        tracing::warn!(
            target: "hsm.company_os.papercuts",
            %company_id,
            %run_id,
            code = %failure.code,
            error = %error,
            "failed to record the papercut for a failed agent run"
        );
    }
}

/// `meta` with the server-established `failure` object merged in.
fn with_failure_meta(
    meta: Option<SqlxJson<Value>>,
    failure: Option<&RunFailure>,
) -> Option<SqlxJson<Value>> {
    let Some(failure) = failure else { return meta };
    let mut merged = meta
        .map(|SqlxJson(value)| value)
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    merged[FAILURE_META_KEY] = failure.to_meta()[FAILURE_META_KEY].clone();
    Some(SqlxJson(merged))
}

/// Terminally classify `running` rows that no liveness mechanism can reach:
/// no worker lease was ever taken (`worker_lease_expires_at IS NULL`), no
/// heartbeat was ever written, and the run started more than `stale_seconds`
/// ago. Both lease reclaimers key on `worker_lease_expires_at <= NOW()`, so a
/// NULL lease is invisible to them forever; the 2026-09-16 ledger carried 57
/// such rows, the oldest from 2026-04-15. This never claims success: the run
/// is recorded as `cancelled` with a reason, an immutable run event first,
/// then a governance receipt, matching `reconcile_expired_host_runs`. Zeron
/// desktop and Company OS terminal runs are excluded: their liveness is the
/// signed grant, which `reconcile_expired_host_runs` settles on expiry.
pub(crate) async fn reconcile_leaseless_running_runs(
    pool: &sqlx::PgPool,
    stale_seconds: i64,
    limit: i64,
) -> Result<u64, sqlx::Error> {
    if stale_seconds < 3_600 || !(1..=200).contains(&limit) {
        return Err(sqlx::Error::Protocol(
            "leaseless reconciliation bounds are invalid (stale_seconds >= 3600, limit 1..=200)"
                .into(),
        ));
    }
    #[derive(sqlx::FromRow)]
    struct Candidate {
        id: Uuid,
        company_id: Uuid,
        task_id: Option<Uuid>,
        external_system: String,
    }
    let candidates = sqlx::query_as::<_, Candidate>(
        r#"SELECT run.id,run.company_id,run.task_id,run.external_system
             FROM agent_runs run
            WHERE run.status='running'
              AND run.worker_lease_expires_at IS NULL
              AND run.worker_lease_heartbeat_at IS NULL
              AND run.external_system NOT IN ('zeron-desktop','companyos-terminal')
              AND run.started_at + make_interval(secs => $1::double precision) < now()
            ORDER BY run.started_at ASC,run.id ASC
            LIMIT $2"#,
    )
    .bind(stale_seconds)
    .bind(limit)
    .fetch_all(pool)
    .await?;

    let mut reconciled = 0_u64;
    let mut reconciled_sample: Vec<String> = Vec::new();
    for candidate in candidates {
        let mut tx =
            company_os_core::database::begin_tenant_transaction(pool, candidate.company_id).await?;
        if let Some(task_id) = candidate.task_id {
            let locked: Option<Uuid> =
                sqlx::query_scalar("SELECT id FROM tasks WHERE company_id=$1 AND id=$2 FOR UPDATE")
                    .bind(candidate.company_id)
                    .bind(task_id)
                    .fetch_optional(&mut *tx)
                    .await?;
            if locked != Some(task_id) {
                continue;
            }
        }
        // Re-check under the row lock so a worker that took a lease between
        // the scan and this transaction keeps its run.
        let still_stale: Option<bool> = sqlx::query_scalar(
            r#"SELECT run.status='running'
                      AND run.worker_lease_expires_at IS NULL
                      AND run.worker_lease_heartbeat_at IS NULL
                      AND run.started_at + make_interval(secs => $3::double precision) < now()
                 FROM agent_runs run
                WHERE run.company_id=$1 AND run.id=$2
                FOR UPDATE OF run"#,
        )
        .bind(candidate.company_id)
        .bind(candidate.id)
        .bind(stale_seconds)
        .fetch_optional(&mut *tx)
        .await?;
        if still_stale != Some(true) {
            tx.commit().await?;
            continue;
        }
        super::run_execution_events::append_guarded_tx(
            &mut tx,
            candidate.id,
            candidate.company_id,
            candidate.task_id,
            &super::run_execution_events::AppendRunEventBody {
                event_type: "leaseless_run_reconciled".into(),
                phase: Some("cancelled".into()),
                lane: Some("liveness_reconciler".into()),
                backend: Some(candidate.external_system.clone()),
                model: None,
                tool_name: None,
                duration_ms: None,
                error_code: Some("run_liveness_evidence_missing".into()),
                fallback_reason: None,
                payload: Some(json!({
                    "classification": "running_without_lease_or_heartbeat_past_stale_window",
                    "stale_seconds": stale_seconds,
                })),
            },
        )
        .await?;
        let failure = RunFailure::server(
            "run_liveness_evidence_missing",
            Some("running_without_lease_or_heartbeat_past_stale_window"),
        );
        let updated = sqlx::query(
            r#"UPDATE agent_runs
                  SET status='cancelled',finished_at=now(),
                      summary='Reconciled run that stayed running with no worker lease or heartbeat past the liveness window.',
                      meta=COALESCE(meta,'{}'::jsonb)||jsonb_build_object(
                          'terminal_reconciliation','hsm.leaseless_running_reconciliation.v1',
                          'historical_original_status','running',
                          'reason','run_liveness_evidence_missing',
                          'outcome_inferred',false)||$3::jsonb
                WHERE company_id=$1 AND id=$2 AND status='running'"#,
        )
        .bind(candidate.company_id)
        .bind(candidate.id)
        .bind(SqlxJson(failure.to_meta()))
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if updated != 1 {
            return Err(sqlx::Error::RowNotFound);
        }
        sqlx::query(
            r#"INSERT INTO governance_events
               (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
               VALUES($1,'liveness_reconciler','leaseless_run_reconciled','agent_run',$2,$3,'warning','system')"#,
        )
        .bind(candidate.company_id)
        .bind(candidate.id.to_string())
        .bind(SqlxJson(json!({
            "status":"cancelled",
            "reason":"run_liveness_evidence_missing",
            "external_system":candidate.external_system,
            "stale_seconds":stale_seconds,
        })))
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        route_run_failure_to_papercuts(
            pool,
            candidate.company_id,
            candidate.id,
            candidate.task_id,
            &candidate.external_system,
            "cancelled",
            &failure,
            "liveness_reconciler",
        )
        .await;
        reconciled += 1;
        if reconciled_sample.len() < 5 {
            reconciled_sample.push(format!("{}/{}", candidate.company_id, candidate.id));
        }
    }
    if reconciled > 0 {
        // One alert per sweep, after every transaction committed: an orphaned
        // run means a worker died without settling, which an operator should
        // hear about even though the reconciler already cancelled the run.
        crate::observability::emit_alert(crate::observability::Alert {
            severity: crate::observability::AlertSeverity::Warning,
            title: "Orphaned agent runs reconciled".to_string(),
            message: format!(
                "Reconciled {reconciled} run(s) that stayed running with no worker lease or heartbeat past the liveness window (company/run, first {}): {}",
                reconciled_sample.len(),
                reconciled_sample.join(", ")
            ),
        });
    }
    Ok(reconciled)
}

/// Ledger labels for one host whose runs settle only through their signed run
/// capability grant. Once the newest grant has expired the host can no longer
/// settle the run, so its liveness is the grant, not a worker lease.
struct HostRunReconcileLabels {
    event_type: &'static str,
    lane: &'static str,
    grant_missing_code: &'static str,
    settlement_missing_code: &'static str,
    summary: &'static str,
    actor: &'static str,
}

fn host_run_reconcile_labels(external_system: &str) -> Option<HostRunReconcileLabels> {
    match external_system {
        "zeron-desktop" => Some(HostRunReconcileLabels {
            event_type: "desktop_run_reconciled",
            lane: "desktop_reconciler",
            grant_missing_code: "desktop_run_capability_grant_missing",
            settlement_missing_code: "desktop_terminal_settlement_missing",
            summary: "Reconciled orphaned Zeron desktop run after signed grant expiry grace.",
            actor: "desktop_run_reconciler",
        }),
        "companyos-terminal" => Some(HostRunReconcileLabels {
            event_type: "terminal_run_reconciled",
            lane: "terminal_reconciler",
            grant_missing_code: "terminal_run_capability_grant_missing",
            settlement_missing_code: "terminal_settlement_missing",
            summary: "Reconciled orphaned Company OS terminal run after signed grant expiry grace.",
            actor: "terminal_run_reconciler",
        }),
        _ => None,
    }
}

/// Terminally classify Zeron desktop and Company OS terminal ledger rows whose
/// latest signed grant has been expired beyond the grace. This never claims
/// success: an absent terminal settlement is recorded as a cancelled orphan,
/// with an immutable run event written before the mutable run row changes.
pub(crate) async fn reconcile_expired_host_runs(
    pool: &sqlx::PgPool,
    grace_seconds: i64,
    limit: i64,
) -> Result<u64, sqlx::Error> {
    if grace_seconds < 0 || !(1..=200).contains(&limit) {
        return Err(sqlx::Error::Protocol(
            "host-run reconciliation bounds are invalid".into(),
        ));
    }
    #[derive(sqlx::FromRow)]
    struct Candidate {
        id: Uuid,
        company_id: Uuid,
        task_id: Option<Uuid>,
        external_system: String,
    }
    let candidates = sqlx::query_as::<_, Candidate>(
        r#"SELECT run.id,run.company_id,run.task_id,run.external_system
             FROM agent_runs run
             LEFT JOIN LATERAL (
                 SELECT (event.payload->>'expires_at_unix')::bigint AS expires_at_unix
                   FROM governance_events event
                  WHERE event.company_id=run.company_id
                    AND event.action='run_capability_grant_issued'
                    AND event.subject_type='agent_run'
                    AND event.subject_id=run.id::text
                  ORDER BY event.created_at DESC,event.id DESC
                  LIMIT 1
             ) latest_grant ON true
            WHERE run.external_system IN ('zeron-desktop','companyos-terminal')
              AND run.status='running'
              AND run.meta->>'execution_mode' IN ('worker','unattended')
              AND CASE
                    WHEN latest_grant.expires_at_unix IS NULL THEN
                      run.started_at + make_interval(secs => $1::double precision) < now()
                    ELSE to_timestamp(latest_grant.expires_at_unix)
                      + make_interval(secs => $1::double precision) < now()
                  END
            ORDER BY run.started_at ASC,run.id ASC
            LIMIT $2"#,
    )
    .bind(grace_seconds)
    .bind(limit)
    .fetch_all(pool)
    .await?;

    let mut reconciled = 0_u64;
    for candidate in candidates {
        let Some(labels) = host_run_reconcile_labels(&candidate.external_system) else {
            continue;
        };
        let mut tx =
            company_os_core::database::begin_tenant_transaction(pool, candidate.company_id).await?;
        if let Some(task_id) = candidate.task_id {
            let locked: Option<Uuid> =
                sqlx::query_scalar("SELECT id FROM tasks WHERE company_id=$1 AND id=$2 FOR UPDATE")
                    .bind(candidate.company_id)
                    .bind(task_id)
                    .fetch_optional(&mut *tx)
                    .await?;
            if locked != Some(task_id) {
                continue;
            }
        }
        let state: Option<(bool, bool)> = sqlx::query_as(
            r#"SELECT run.status='running' AND CASE
                    WHEN latest_grant.expires_at_unix IS NULL THEN
                      run.started_at + make_interval(secs => $3::double precision) < now()
                    ELSE to_timestamp(latest_grant.expires_at_unix)
                      + make_interval(secs => $3::double precision) < now()
                  END AS still_expired,
                  latest_grant.expires_at_unix IS NULL AS grant_missing
                 FROM agent_runs run
                 LEFT JOIN LATERAL (
                     SELECT (event.payload->>'expires_at_unix')::bigint AS expires_at_unix
                       FROM governance_events event
                      WHERE event.company_id=run.company_id
                        AND event.action='run_capability_grant_issued'
                        AND event.subject_type='agent_run'
                        AND event.subject_id=run.id::text
                      ORDER BY event.created_at DESC,event.id DESC
                      LIMIT 1
                 ) latest_grant ON true
                WHERE run.company_id=$1 AND run.id=$2
                  AND run.meta->>'execution_mode' IN ('worker','unattended')
                FOR UPDATE OF run"#,
        )
        .bind(candidate.company_id)
        .bind(candidate.id)
        .bind(grace_seconds)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((true, grant_missing)) = state else {
            tx.commit().await?;
            continue;
        };
        let failure = RunFailure::server(
            if grant_missing {
                labels.grant_missing_code
            } else {
                labels.settlement_missing_code
            },
            Some(if grant_missing {
                "orphaned_without_signed_grant_after_grace"
            } else {
                "orphaned_after_grant_expiry_grace"
            }),
        );
        super::run_execution_events::append_guarded_tx(
            &mut tx,
            candidate.id,
            candidate.company_id,
            candidate.task_id,
            &super::run_execution_events::AppendRunEventBody {
                event_type: labels.event_type.into(),
                phase: Some("cancelled".into()),
                lane: Some(labels.lane.into()),
                backend: Some(candidate.external_system.clone()),
                model: None,
                tool_name: None,
                duration_ms: None,
                error_code: Some(
                    if grant_missing {
                        labels.grant_missing_code
                    } else {
                        labels.settlement_missing_code
                    }
                    .into(),
                ),
                fallback_reason: None,
                payload: Some(json!({
                    "classification": if grant_missing {
                        "orphaned_without_signed_grant_after_grace"
                    } else {
                        "orphaned_after_grant_expiry_grace"
                    },
                    "grace_seconds":grace_seconds,
                })),
            },
        )
        .await?;
        let updated = sqlx::query(
            r#"UPDATE agent_runs
                  SET status='cancelled',finished_at=now(),summary=$3,
                      meta=COALESCE(meta,'{}'::jsonb)||$4::jsonb
                WHERE company_id=$1 AND id=$2 AND status='running'"#,
        )
        .bind(candidate.company_id)
        .bind(candidate.id)
        .bind(labels.summary)
        .bind(SqlxJson(failure.to_meta()))
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if updated != 1 {
            return Err(sqlx::Error::RowNotFound);
        }
        sqlx::query(
            r#"INSERT INTO governance_events
               (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
               VALUES($1,$4,$5,'agent_run',$2,$3,'warning','system')"#,
        )
        .bind(candidate.company_id)
        .bind(candidate.id.to_string())
        .bind(SqlxJson(json!({
            "status":"cancelled",
            "reason": if grant_missing {
                "signed_grant_missing_after_admission_grace"
            } else {
                "signed_grant_expired_without_terminal_settlement"
            },
            "grace_seconds":grace_seconds,
        })))
        .bind(labels.actor)
        .bind(labels.event_type)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        route_run_failure_to_papercuts(
            pool,
            candidate.company_id,
            candidate.id,
            candidate.task_id,
            &candidate.external_system,
            "cancelled",
            &failure,
            labels.actor,
        )
        .await;
        reconciled += 1;
    }
    Ok(reconciled)
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/agent-runs",
            get(list_agent_runs).post(post_agent_run),
        )
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id",
            get(get_agent_run).patch(patch_agent_run),
        )
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id/resume",
            post(resume_agent_run),
        )
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id/verify",
            get(verify_agent_run),
        )
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id/replay-recording",
            get(super::tool_cycle_journal::get_run_replay_recording),
        )
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id/feedback",
            post(post_run_feedback),
        )
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id/feedback/:event_id/promote-task",
            post(post_promote_feedback_to_task),
        )
}

#[derive(FromRow, Serialize, Clone)]
struct AgentRunRow {
    id: Uuid,
    company_id: Uuid,
    task_id: Option<Uuid>,
    company_agent_id: Option<Uuid>,
    external_run_id: Option<String>,
    external_system: String,
    status: String,
    started_at: String,
    finished_at: Option<String>,
    summary: Option<String>,
    meta: SqlxJson<Value>,
}

fn canonicalize_public_backend(value: &mut Value) {
    if let Some(canonical) = value
        .as_str()
        .and_then(super::adapter_protocol::canonical_execution_backend)
    {
        *value = Value::String(canonical.to_string());
    }
}

fn sanitize_agent_run_meta_patch(meta: &Value) -> SqlxJson<Value> {
    let mut value = meta.clone();
    if let Some(object) = value.as_object_mut() {
        // Approval pause accounting is written only by the verified Pi adapter.
        object.remove("pi_approval_pause");
        object.remove("pi_paused_ms");
        object.remove("external_adapter");
        object.remove("execution_mode");
        object.remove("task_lifecycle_authority");
        object.remove("result_classification");
        // Provider turns may append receipts, but model affinity is an
        // immutable admission snapshot. Changing it requires a new run.
        object.remove("model");
        object.remove("model_source");
        object.remove("provider");
        object.remove("requested_model");
        object.remove("effective_model");
        object.remove("fallback_reason");
        object.remove(HOST_MODEL_BINDING_META_KEY);
        // Subagent authority is a server-resolved admission snapshot. A run
        // update may append receipts, but it must never widen or rewrite the
        // policy version that minted its signed capability grant.
        object.remove("allow_subagents");
        object.remove("subagent_policy");
        object.remove("policy_version");
        object.remove("request_allow_subagents");
        object.remove("request_desktop_control");
        // Only the server writes the failure record, from the validated
        // `failure` field or its own reconcilers.
        object.remove(FAILURE_META_KEY);
    }
    SqlxJson(value)
}

fn model_affinity_declared(meta: &Value) -> bool {
    [
        "model",
        "provider",
        "model_source",
        "requested_model",
        "effective_model",
        "fallback_reason",
    ]
    .iter()
    .any(|key| meta.get(*key).is_some())
}

fn idempotent_binding_conflicts(incoming_meta: Option<&Value>, stored_meta: &Value) -> bool {
    let incoming_binding = incoming_meta
        .and_then(Value::as_object)
        .and_then(|meta| meta.get(HOST_MODEL_BINDING_META_KEY));
    let stored_binding = stored_meta.get(HOST_MODEL_BINDING_META_KEY);
    incoming_binding.is_some() && incoming_binding != stored_binding
}

fn run_requires_attended_capability(row: &AgentRunRow) -> bool {
    matches!(
        row.external_system.as_str(),
        "zeron-desktop" | "companyos-terminal"
    ) && matches!(
        row.meta.0.get("execution_mode").and_then(Value::as_str),
        Some("worker" | "unattended")
    )
}

/// Reuse the canonical signed issuance and immutable receipt for an admitted
/// external Pi run. The caller owns the task/run transaction and seals policy
/// before invoking this helper; credentials are provisioned separately.
pub(crate) async fn issue_external_pi_capability_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    actor: &str,
    role: &str,
) -> Result<SignedRunCapabilityGrant, (StatusCode, Json<Value>)> {
    let row = sqlx::query_as::<_, AgentRunRow>(
        "SELECT id,company_id,task_id,company_agent_id,external_run_id,external_system,status,started_at::text,finished_at::text,summary,meta FROM agent_runs WHERE company_id=$1 AND id=$2 AND external_system='external_adapter' AND status='running' FOR UPDATE",
    ).bind(company_id).bind(run_id).fetch_one(&mut **tx).await.map_err(|error| (
        StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error":error.to_string()}))
    ))?;
    issue_attended_run_capability_tx(
        tx,
        company_id,
        &row,
        actor,
        &json!({"identity":{"role":role}}),
        false,
    )
    .await
}

async fn issue_attended_run_capability_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    row: &AgentRunRow,
    actor: &str,
    governance: &Value,
    platform_authority: bool,
) -> Result<SignedRunCapabilityGrant, (StatusCode, Json<Value>)> {
    let workspace_roots = row
        .meta
        .0
        .get("requested_workspace_roots")
        .and_then(Value::as_array)
        .map(|roots| {
            roots
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .filter(|roots| !roots.is_empty())
        .ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": "run_capability_workspace_required",
                    "message": "governed attended admission requires an exact workspace root",
                })),
            )
        })?;
    let provider = row
        .meta
        .0
        .get("provider")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"run_capability_provider_required"})),
            )
        })?;
    let model = row
        .meta
        .0
        .get("model")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"run_capability_model_required"})),
            )
        })?;
    let role = governance
        .pointer("/identity/role")
        .and_then(Value::as_str)
        .unwrap_or(if platform_authority {
            "platform"
        } else {
            "member"
        });
    let issued_at_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":"run capability clock is unavailable"})),
            )
        })?
        .as_secs() as i64;
    let desktop_control_enabled = row.external_system == "zeron-desktop"
        && row
            .meta
            .0
            .get("request_desktop_control")
            .and_then(Value::as_bool)
            == Some(true)
        && super::desktop_control::local_adapter::local_desktop_control_authorized(
            company_id, actor,
        );
    let world_builder_enabled = world_builder_capability::enabled_tx(tx, company_id, row.task_id)
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":error.to_string()})),
            )
        })?;
    let grant = issue_task_capability_grant_from_environment(
        RunCapabilityGrantRequest {
            company_id,
            run_id: row.id,
            task_id: row.task_id,
            principal: actor.to_owned(),
            role: role.to_owned(),
            provider: provider.to_owned(),
            model: model.to_owned(),
            workspace_roots,
            policy_version: row
                .meta
                .0
                .get("policy_version")
                .and_then(Value::as_str)
                .map(str::to_owned),
            guardrail_contract_digest: row
                .meta
                .0
                .get("effective_guardrail_digest")
                .and_then(Value::as_str)
                .map(str::to_owned),
            allow_subagents: row
                .meta
                .0
                .get("allow_subagents")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            budget_monthly_cents: row
                .meta
                .0
                .pointer("/subagent_policy/budget_monthly_cents")
                .and_then(Value::as_i64)
                .and_then(|value| i32::try_from(value).ok()),
            issued_at_unix,
            expires_at_unix: issued_at_unix
                + if row.external_system == "companyos-terminal" {
                    60 * 60
                } else {
                    15 * 60
                },
        },
        desktop_control_enabled,
        world_builder_enabled,
    )
    .map_err(|error| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "error": "run_capability_signing_unavailable",
                "message": error,
            })),
        )
    })?;
    sqlx::query(
        r#"INSERT INTO governance_events
             (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, $2, 'run_capability_grant_issued', 'agent_run', $3, $4, 'info', 'system')"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(row.id.to_string())
    .bind(SqlxJson(json!({
        "schema": "hsm.company_os.run_capability_grant_issued.v1",
        "grant_id": grant.claims.grant_id,
        "company_id": grant.claims.company_id,
        "run_id": row.id,
        "task_id": row.task_id,
        "principal": actor,
        "role": grant.claims.role,
        "provider": grant.claims.provider,
        "model": grant.claims.model,
        "scopes": grant.claims.scopes,
        "policy_version": grant.claims.policy_version,
        "guardrail_contract_digest": grant.claims.guardrail_contract_digest,
        "mcp_tools": grant.claims.mcp_tools,
        "workspace_roots": grant.claims.workspace_roots,
        "command_prefixes": grant.claims.command_prefixes,
        "egress_domains": grant.claims.egress_domains,
        "native_tools": grant.claims.native_tools,
        "allow_subagents": grant.claims.allow_subagents,
        "budget_monthly_cents": grant.claims.budget_monthly_cents,
        "risk_ceiling": grant.claims.risk_ceiling,
        "issued_at_unix": grant.claims.issued_at_unix,
        "expires_at_unix": grant.claims.expires_at_unix,
        "delegable": grant.claims.delegable,
        "signature_sha256": format!("sha256:{:x}", Sha256::digest(grant.signature.as_bytes())),
    })))
    .execute(&mut **tx)
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": error.to_string()})),
        )
    })?;
    Ok(grant)
}

impl AgentRunRow {
    fn public_projection(mut self) -> Self {
        if let Some(meta) = self.meta.0.as_object_mut() {
            if let Some(backend) = meta.get_mut("execution_backend") {
                canonicalize_public_backend(backend);
            }
            if let Some(envelope) = meta
                .get_mut("execution_envelope")
                .and_then(Value::as_object_mut)
            {
                if let Some(backend) = envelope.get_mut("execution_backend") {
                    canonicalize_public_backend(backend);
                }
            }
            if let Some(envelope) = meta.remove("execution_envelope") {
                meta.insert(
                    "execution_envelope_evidence".into(),
                    json!({
                        "schema": envelope.get("schema"),
                        "runtime_surface": envelope.get("runtime_surface"),
                        "context_digest": envelope.get("context_digest"),
                        "prompt_digest": envelope.get("prompt_digest"),
                        "worker_lane": envelope.get("worker_lane"),
                        "execution_backend": envelope.get("execution_backend"),
                        "skill_slug": envelope.get("skill_slug"),
                        "risk_level": envelope.get("risk_level"),
                        "ralph_iterations": envelope.get("ralph_iterations"),
                        "high_risk": envelope.get("high_risk"),
                        "budget_agent_id": envelope.get("budget_agent_id"),
                        "approval_snapshot": envelope.get("approval_snapshot"),
                        "workflow_definition_refs": envelope.get("workflow_definition_refs"),
                        "envelope_digest": meta.get("execution_envelope_digest"),
                        "redacted": true,
                    }),
                );
            }
        }
        // Composition evidence is server-owned and safe to expose: it is only
        // a schema/digest pair, never the underlying provider credentials or
        // prompt contents.
        if self.status != "settlement_pending" {
            return self;
        }
        let source = self.meta.0.as_object();
        self.summary = None;
        self.finished_at = None;
        self.meta = SqlxJson(json!({
            "execution_mode": source.and_then(|meta| meta.get("execution_mode")),
            "task_lifecycle_authority": source
                .and_then(|meta| meta.get("task_lifecycle_authority")),
            "dispatch_generation": source.and_then(|meta| meta.get("dispatch_generation")),
            "execution_backend": source.and_then(|meta| meta.get("execution_backend")),
            "execution_envelope_evidence": source
                .and_then(|meta| meta.get("execution_envelope_evidence")),
            "runtime_composition_schema": source
                .and_then(|meta| meta.get("runtime_composition_schema")),
            "runtime_composition_digest": source
                .and_then(|meta| meta.get("runtime_composition_digest")),
            "provider": source.and_then(|meta| meta.get("provider")),
            "model": source.and_then(|meta| meta.get("model")),
            "model_source": source.and_then(|meta| meta.get("model_source")),
            "requested_model": source.and_then(|meta| meta.get("requested_model")),
            "effective_model": source.and_then(|meta| meta.get("effective_model")),
            "host_model_binding": source.and_then(|meta| meta.get(HOST_MODEL_BINDING_META_KEY)),
            "external_close_required": true,
            "result_withheld_until_settlement": true,
        }));
        self
    }
}

#[derive(FromRow, Serialize, Clone)]
struct RunLeaseProjection {
    run_id: Uuid,
    native_session_id: Option<String>,
    worker_lease_generation: Option<Uuid>,
    worker_lease_expires_at: Option<chrono::DateTime<chrono::Utc>>,
    worker_lease_heartbeat_at: Option<chrono::DateTime<chrono::Utc>>,
    recovery_count: i64,
}

fn public_run_with_lease(run: AgentRunRow, lease: Option<&RunLeaseProjection>) -> Value {
    let mut value = serde_json::to_value(run.public_projection()).unwrap_or_else(|_| json!({}));
    if let Value::Object(object) = &mut value {
        object.insert(
            "lease".into(),
            lease
                .and_then(|lease| serde_json::to_value(lease).ok())
                .unwrap_or(Value::Null),
        );
    }
    value
}

#[derive(FromRow, Serialize)]
struct FeedbackEventRow {
    id: Uuid,
    run_id: Uuid,
    company_id: Uuid,
    step_index: Option<i32>,
    step_external_id: Option<String>,
    actor: String,
    kind: String,
    body: String,
    created_at: String,
    spawned_task_id: Option<Uuid>,
}

#[derive(Deserialize)]
struct ListRunsQuery {
    #[serde(default)]
    task_id: Option<Uuid>,
    #[serde(default)]
    company_agent_id: Option<Uuid>,
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    needs_human: Option<bool>,
    #[serde(default)]
    execution_mode: Option<String>,
    #[serde(default)]
    operator_inbox: Option<bool>,
}

#[derive(Deserialize)]
struct CreateRunBody {
    #[serde(default)]
    task_id: Option<Uuid>,
    #[serde(default)]
    company_agent_id: Option<Uuid>,
    #[serde(default)]
    external_run_id: Option<String>,
    #[serde(default)]
    external_system: Option<String>,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    meta: Option<Value>,
}

#[derive(Deserialize)]
struct PatchRunBody {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    expected_status: Option<String>,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    meta: Option<Value>,
    #[serde(default)]
    finished_at: Option<bool>,
    /// Why the run ended in `error` or `cancelled`. An `error` without one is
    /// recorded as `host_reason_unreported`.
    #[serde(default)]
    failure: Option<run_failure::ReportedFailure>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ResumePhase {
    Claim,
    Complete,
    Reconcile,
}

#[derive(Deserialize)]
struct ResumeRunBody {
    task_id: Uuid,
    claim_id: String,
    phase: ResumePhase,
    #[serde(default)]
    replacement_run_id: Option<Uuid>,
    #[serde(default)]
    reason: Option<String>,
}

#[derive(Deserialize)]
struct FeedbackBody {
    #[serde(default, rename = "actor")]
    _actor: String,
    body: String,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    step_index: Option<i32>,
    #[serde(default)]
    step_external_id: Option<String>,
}

#[derive(Deserialize)]
struct PromoteBody {
    title: String,
    #[serde(default)]
    coach_project: bool,
    #[serde(default)]
    specification: Option<String>,
    #[serde(default)]
    owner_persona: Option<String>,
    #[serde(default)]
    priority: Option<i32>,
    #[serde(default)]
    workspace_attachment_paths: Option<Vec<String>>,
    #[serde(default)]
    capability_refs: Option<Vec<Value>>,
}

/// Admission for `agent_runs.status`. The vocabulary and the meaning of each
/// value — including which are terminal — live in
/// [`super::run_status::RunStatus`]; this is only the surface wrapper that keeps
/// the `&'static str` shape callers expect.
fn normalize_run_status(s: &str) -> Result<&'static str, &'static str> {
    RunStatus::parse_agent_run(s).map(RunStatus::as_str)
}

fn normalize_public_run_mutation_status(s: &str) -> Result<&'static str, &'static str> {
    match normalize_run_status(s)? {
        "settlement_pending" => Err("settlement_pending is owned by canonical execution lanes"),
        // Parking is owned by the sensor lane, which must also write the
        // durable `run_wait_conditions` row. A public caller that could set
        // `deferred` on its own would park a run with no resume condition —
        // a hang with no poller able to clear it.
        "deferred" => Err("deferred is owned by the sensor lane"),
        status => Ok(status),
    }
}

fn normalize_feedback_kind(s: &str) -> Result<&'static str, &'static str> {
    match s.trim().to_ascii_lowercase().as_str() {
        "comment" => Ok("comment"),
        "correction" => Ok("correction"),
        "blocker" => Ok("blocker"),
        "praise" => Ok("praise"),
        _ => Err("kind must be comment|correction|blocker|praise"),
    }
}

fn normalize_execution_mode(s: &str) -> Result<&'static str, &'static str> {
    match s.trim().to_ascii_lowercase().as_str() {
        "worker" => Ok("worker"),
        // Keep the explicit unattended spelling available to host adapters.
        // Native scheduler rows still use `worker`, but an unattended caller
        // must be distinguishable at admission so the company-adopted
        // fallback policy can be enforced instead of inferred later.
        "unattended" => Ok("unattended"),
        "llm_simulated" => Ok("llm_simulated"),
        "pending" => Ok("pending"),
        "smol_code" => Ok("smol_code"),
        "ax_gate" => Ok("ax_gate"),
        _ => {
            Err("execution_mode must be worker|unattended|llm_simulated|pending|smol_code|ax_gate")
        }
    }
}

fn host_external_system_requires_binding(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "codex"
            | "codex_host"
            | "codex_harness"
            | "claude"
            | "claude_host"
            | "claude_cli"
            | "claude_harness"
            | "zeron"
            | "zeron_host"
            | "zeron_desktop"
            | "zeron-desktop"
            | "companyos-terminal"
            | "zeron_harness"
            | "omp"
            | "pi"
            | "subs"
            | "subscription"
            | "local"
            | "ollama"
            | "openrouter"
            | "openai"
            | "anthropic"
            | "google"
            | "gemini"
            | "claude-code"
    )
}

async fn ensure_task_in_company(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    task_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM tasks WHERE id = $1 AND company_id = $2)",
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_one(pool)
    .await
}

async fn ensure_agent_in_company(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    agent_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM company_agents WHERE id = $1 AND company_id = $2)",
    )
    .bind(agent_id)
    .bind(company_id)
    .fetch_one(pool)
    .await
}

async fn list_agent_runs(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(q): Query<ListRunsQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let limit = q.limit.unwrap_or(50);
    if !(1..=200).contains(&limit) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"limit must be between 1 and 200"})),
        ));
    }
    let offset = q.offset.unwrap_or(0);
    if !(0..=100_000).contains(&offset) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"offset must be between 0 and 100000"})),
        ));
    }

    let status_filter = q
        .status
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(normalize_run_status)
        .transpose()
        .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))))?
        .map(str::to_string);
    let needs_human_filter = q.needs_human;
    let execution_mode_filter = q
        .execution_mode
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(normalize_execution_mode)
        .transpose()
        .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))))?
        .map(str::to_string);
    let inbox_only = q.operator_inbox.unwrap_or(false);

    let rows: Vec<AgentRunRow> = match (q.task_id, q.company_agent_id) {
        (Some(t), Some(a)) => {
            let sql = r#"SELECT ar.id, ar.company_id, ar.task_id, ar.company_agent_id, ar.external_run_id, ar.external_system, ar.status,
                  ar.started_at::text, ar.finished_at::text, ar.summary, ar.meta
           FROM agent_runs ar
           LEFT JOIN tasks tsk ON tsk.id = ar.task_id AND tsk.company_id = ar.company_id
           WHERE ar.company_id = $1 AND ar.task_id = $2 AND ar.company_agent_id = $3
             AND ($4::text IS NULL OR ar.status = $4)
             AND ($5::boolean IS NULL OR COALESCE(tsk.requires_human, false) = $5)
             AND ($6::text IS NULL OR COALESCE(ar.meta->>'execution_mode', '') = $6)
             AND (
               $7::boolean IS DISTINCT FROM TRUE
               OR COALESCE(tsk.requires_human, false) = TRUE
               OR ar.status IN ('waiting', 'error', 'cancelled')
               OR COALESCE(ar.meta->>'needs_human', '') = 'true'
             )
           ORDER BY ar.started_at DESC,ar.id DESC LIMIT $8 OFFSET $9"#;
            sqlx::query_as::<_, AgentRunRow>(sql)
                .bind(company_id)
                .bind(t)
                .bind(a)
                .bind(status_filter.as_deref())
                .bind(needs_human_filter)
                .bind(execution_mode_filter.as_deref())
                .bind(inbox_only)
                .bind(limit)
                .bind(offset)
                .fetch_all(pool)
                .await
        }
        (Some(t), None) => {
            let sql = r#"SELECT ar.id, ar.company_id, ar.task_id, ar.company_agent_id, ar.external_run_id, ar.external_system, ar.status,
                  ar.started_at::text, ar.finished_at::text, ar.summary, ar.meta
           FROM agent_runs ar
           LEFT JOIN tasks tsk ON tsk.id = ar.task_id AND tsk.company_id = ar.company_id
           WHERE ar.company_id = $1 AND ar.task_id = $2
             AND ($3::text IS NULL OR ar.status = $3)
             AND ($4::boolean IS NULL OR COALESCE(tsk.requires_human, false) = $4)
             AND ($5::text IS NULL OR COALESCE(ar.meta->>'execution_mode', '') = $5)
             AND (
               $6::boolean IS DISTINCT FROM TRUE
               OR COALESCE(tsk.requires_human, false) = TRUE
               OR ar.status IN ('waiting', 'error', 'cancelled')
               OR COALESCE(ar.meta->>'needs_human', '') = 'true'
             )
           ORDER BY ar.started_at DESC,ar.id DESC LIMIT $7 OFFSET $8"#;
            sqlx::query_as::<_, AgentRunRow>(sql)
                .bind(company_id)
                .bind(t)
                .bind(status_filter.as_deref())
                .bind(needs_human_filter)
                .bind(execution_mode_filter.as_deref())
                .bind(inbox_only)
                .bind(limit)
                .bind(offset)
                .fetch_all(pool)
                .await
        }
        (None, Some(a)) => {
            let sql = r#"SELECT ar.id, ar.company_id, ar.task_id, ar.company_agent_id, ar.external_run_id, ar.external_system, ar.status,
                  ar.started_at::text, ar.finished_at::text, ar.summary, ar.meta
           FROM agent_runs ar
           LEFT JOIN tasks tsk ON tsk.id = ar.task_id AND tsk.company_id = ar.company_id
           WHERE ar.company_id = $1 AND ar.company_agent_id = $2
             AND ($3::text IS NULL OR ar.status = $3)
             AND ($4::boolean IS NULL OR COALESCE(tsk.requires_human, false) = $4)
             AND ($5::text IS NULL OR COALESCE(ar.meta->>'execution_mode', '') = $5)
             AND (
               $6::boolean IS DISTINCT FROM TRUE
               OR COALESCE(tsk.requires_human, false) = TRUE
               OR ar.status IN ('waiting', 'error', 'cancelled')
               OR COALESCE(ar.meta->>'needs_human', '') = 'true'
             )
           ORDER BY ar.started_at DESC,ar.id DESC LIMIT $7 OFFSET $8"#;
            sqlx::query_as::<_, AgentRunRow>(sql)
                .bind(company_id)
                .bind(a)
                .bind(status_filter.as_deref())
                .bind(needs_human_filter)
                .bind(execution_mode_filter.as_deref())
                .bind(inbox_only)
                .bind(limit)
                .bind(offset)
                .fetch_all(pool)
                .await
        }
        (None, None) => {
            let sql = r#"SELECT ar.id, ar.company_id, ar.task_id, ar.company_agent_id, ar.external_run_id, ar.external_system, ar.status,
                  ar.started_at::text, ar.finished_at::text, ar.summary, ar.meta
           FROM agent_runs ar
           LEFT JOIN tasks tsk ON tsk.id = ar.task_id AND tsk.company_id = ar.company_id
           WHERE ar.company_id = $1
             AND ($2::text IS NULL OR ar.status = $2)
             AND ($3::boolean IS NULL OR COALESCE(tsk.requires_human, false) = $3)
             AND ($4::text IS NULL OR COALESCE(ar.meta->>'execution_mode', '') = $4)
             AND (
               $5::boolean IS DISTINCT FROM TRUE
               OR COALESCE(tsk.requires_human, false) = TRUE
               OR ar.status IN ('waiting', 'error', 'cancelled')
               OR COALESCE(ar.meta->>'needs_human', '') = 'true'
             )
           ORDER BY ar.started_at DESC,ar.id DESC LIMIT $6 OFFSET $7"#;
            sqlx::query_as::<_, AgentRunRow>(sql)
                .bind(company_id)
                .bind(status_filter.as_deref())
                .bind(needs_human_filter)
                .bind(execution_mode_filter.as_deref())
                .bind(inbox_only)
                .bind(limit)
                .bind(offset)
                .fetch_all(pool)
                .await
        }
    }
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    let run_ids = rows.iter().map(|run| run.id).collect::<Vec<_>>();
    let leases = if run_ids.is_empty() {
        Vec::new()
    } else {
        sqlx::query_as::<_, RunLeaseProjection>(
            r#"SELECT run.id AS run_id,run.native_session_id,run.worker_lease_generation,
                      run.worker_lease_expires_at,run.worker_lease_heartbeat_at,
                      (SELECT count(*)::bigint FROM task_events event
                       WHERE event.company_id=run.company_id
                         AND event.task_id=run.task_id
                         AND event.event_type='execution_recovered'
                         AND event.payload->>'run_id'=run.id::text) AS recovery_count
               FROM agent_runs run
               WHERE run.company_id=$1 AND run.id=ANY($2)"#,
        )
        .bind(company_id)
        .bind(&run_ids)
        .fetch_all(pool)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?
    };
    let leases = leases
        .into_iter()
        .map(|lease| (lease.run_id, lease))
        .collect::<HashMap<_, _>>();
    let rows: Vec<_> = rows
        .into_iter()
        .map(|run| public_run_with_lease(run.clone(), leases.get(&run.id)))
        .collect();
    Ok(Json(
        json!({ "runs": rows, "limit": limit, "offset": offset }),
    ))
}

async fn post_agent_run(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<CreateRunBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let ext_sys = body
        .external_system
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("hsm")
        .to_string();
    let ext_run = body
        .external_run_id
        .as_ref()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    if ext_sys != "operator-chat" && ext_run.is_none() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "external_run_id required for non-chat triggers" })),
        ));
    }

    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;
    admission.require_company(company_id)?;

    if let Some(tid) = body.task_id {
        if !ensure_task_in_company(pool, company_id, tid)
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": e.to_string() })),
                )
            })?
        {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "task_id not in company" })),
            ));
        }
    }
    if let Some(aid) = body.company_agent_id {
        if !ensure_agent_in_company(pool, company_id, aid)
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": e.to_string() })),
                )
            })?
        {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "company_agent_id not in company" })),
            ));
        }
    }

    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;

    if let Some(ext) = ext_run {
        let existing: Option<AgentRunRow> = sqlx::query_as::<_, AgentRunRow>(
            r#"SELECT id, company_id, task_id, company_agent_id, external_run_id, external_system, status,
                      started_at::text, finished_at::text, summary, meta
               FROM agent_runs
               WHERE company_id = $1 AND external_system = $2 AND external_run_id = $3
               FOR UPDATE"#,
        )
        .bind(company_id)
        .bind(&ext_sys)
        .bind(ext)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;
        if let Some(r) = existing {
            // Idempotency must not become a way to smuggle a different model
            // authority into an already-admitted run.  The first admission
            // owns the immutable binding; a retry may omit metadata, but when
            // it supplies a binding it has to reproduce that exact snapshot.
            let incoming_meta = body.meta.as_ref();
            let incoming_has_binding = incoming_meta
                .and_then(Value::as_object)
                .and_then(|meta| meta.get(HOST_MODEL_BINDING_META_KEY))
                .is_some();
            if incoming_meta.is_some_and(model_affinity_declared) && !incoming_has_binding {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Json(json!({
                        "error": "host_model_binding_required",
                        "message": "an idempotent retry cannot supply raw model metadata without its immutable host_model_binding",
                    })),
                ));
            }
            if idempotent_binding_conflicts(incoming_meta, &r.meta.0) {
                return Err((
                    StatusCode::CONFLICT,
                    Json(json!({
                        "error": "host_model_binding_immutable_conflict",
                        "message": "the idempotent run already has a different immutable host model binding",
                    })),
                ));
            }
            let run_capability_grant = if run_requires_attended_capability(&r) {
                if r.status != "running" {
                    return Err((
                        StatusCode::CONFLICT,
                        Json(json!({
                            "error": "run_capability_run_inactive",
                            "message": "an idempotent retry cannot renew execution authority for a terminal run",
                        })),
                    ));
                }
                // Idempotency must not become a way for a different principal to
                // mint a live signed grant for a run it never admitted: only the
                // principal recorded on the run's own `agent_run_created` event
                // (or platform authority) may renew execution authority here.
                let admitting_actor: Option<String> = sqlx::query_scalar(
                    r#"SELECT actor FROM governance_events
                        WHERE company_id=$1 AND action='agent_run_created'
                          AND subject_type='agent_run' AND subject_id=$2
                        ORDER BY created_at ASC,id ASC LIMIT 1"#,
                )
                .bind(company_id)
                .bind(r.id.to_string())
                .fetch_optional(&mut *tx)
                .await
                .map_err(|e| {
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({ "error": e.to_string() })),
                    )
                })?;
                if !admission.platform_authority
                    && admitting_actor.as_deref() != Some(actor.as_str())
                {
                    return Err((
                        StatusCode::FORBIDDEN,
                        Json(json!({
                            "error": "run_capability_grant_principal_mismatch",
                            "message": "an idempotent retry may only renew execution authority for the principal that originally admitted this run",
                        })),
                    ));
                }
                Some(
                    issue_attended_run_capability_tx(
                        &mut tx,
                        company_id,
                        &r,
                        &actor,
                        &governance,
                        admission.platform_authority,
                    )
                    .await?,
                )
            } else {
                None
            };
            tx.commit().await.map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": e.to_string() })),
                )
            })?;
            return Ok((
                StatusCode::OK,
                Json(json!({
                    "run": r.public_projection(),
                    "idempotent": true,
                    "run_capability_grant": run_capability_grant,
                })),
            ));
        }
    }

    let mut meta_v = body.meta.unwrap_or_else(|| json!({}));
    if !meta_v.is_object() {
        meta_v = json!({});
    }
    if let Some(object) = meta_v.as_object_mut() {
        object.remove("pi_approval_pause");
        object.remove("pi_paused_ms");
    }
    let mode_raw = meta_v
        .get("execution_mode")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let normalized_mode = if let Some(mode) = mode_raw {
        normalize_execution_mode(&mode)
            .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))))?
            .to_string()
    } else if ext_sys == "operator-chat" || ext_sys == "skill-run-api" {
        "llm_simulated".to_string()
    } else {
        "pending".to_string()
    };
    if let Some(obj) = meta_v.as_object_mut() {
        obj.insert("execution_mode".to_string(), json!(normalized_mode));
        if body.task_id.is_some() {
            obj.insert("task_lifecycle_authority".to_string(), json!("none"));
            obj.insert(
                "result_classification".to_string(),
                json!("observational_nonterminal"),
            );
        }
    }
    let requested_allow_subagents = match meta_v.get("request_allow_subagents") {
        None => false,
        Some(Value::Bool(requested)) => *requested,
        Some(_) => {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": "run_subagent_request_invalid",
                    "message": "request_allow_subagents must be a boolean",
                })),
            ));
        }
    };
    if let Some(obj) = meta_v.as_object_mut() {
        obj.remove("request_allow_subagents");
    }
    let active_policy: Option<(String, SqlxJson<Value>)> = sqlx::query_as(
        r#"SELECT version,policy
           FROM runtime_policy_versions
           WHERE company_id=$1 AND is_active=true
           ORDER BY activated_at DESC
           LIMIT 1"#,
    )
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    let (policy_version, active_policy_document, subagent_policy) = match active_policy {
        Some((version, policy)) => {
            let subagent_policy = if requested_allow_subagents {
                super::runtime_policy_apply::subagent_capability_from_policy(&policy.0).map_err(
                    |message| {
                        (
                            StatusCode::SERVICE_UNAVAILABLE,
                            Json(json!({
                                "error": "run_subagent_policy_invalid",
                                "message": message,
                            })),
                        )
                    },
                )?
            } else {
                super::runtime_policy_apply::SubagentCapabilityPolicy::default()
            };
            (Some(version), Some(policy.0), subagent_policy)
        }
        None => (
            None,
            None,
            super::runtime_policy_apply::SubagentCapabilityPolicy::default(),
        ),
    };
    let allow_subagents = requested_allow_subagents && subagent_policy.enabled;
    let mut effective_task_id = body.task_id;
    if allow_subagents && effective_task_id.is_none() {
        let display_number = super::http_tasks::next_task_display_number_tx(&mut tx, company_id)
            .await
            .map_err(|error| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({"error": error.to_string()})),
                )
            })?;
        let model = meta_v
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or("selected model");
        let title = format!("Governed agent session · {model}");
        let task_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO tasks
               (company_id,title,specification,state,owner_persona,checked_out_by,display_number)
               VALUES($1,$2,$3,'in_progress',$4,$4,$5)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(&title)
        .bind("Server-owned parent task for a selected governed run with subagent capability.")
        .bind(&actor)
        .bind(display_number)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": error.to_string()})),
            )
        })?;
        super::human_preferences::bind_task_subject_tx(
            &mut tx,
            company_id,
            task_id,
            None,
            &governance,
        )
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": error.to_string()})),
            )
        })?;
        sqlx::query(
            r#"INSERT INTO governance_events
               (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
               VALUES($1,$2,'task_created','task',$3,$4,'info','system')"#,
        )
        .bind(company_id)
        .bind(&actor)
        .bind(task_id.to_string())
        .bind(SqlxJson(json!({
            "schema":"company_os.governed_parent_task_created.v1",
            "task_id":task_id,
            "title":title,
            "display_number":display_number,
            "reason":"selected_run_subagent_capability",
        })))
        .execute(&mut *tx)
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": error.to_string()})),
            )
        })?;
        effective_task_id = Some(task_id);
    }
    if let Some(obj) = meta_v.as_object_mut() {
        if let Some(task_id) = effective_task_id {
            obj.insert("task_lifecycle_authority".to_string(), json!("none"));
            obj.insert(
                "result_classification".to_string(),
                json!("observational_nonterminal"),
            );
            if body.task_id.is_none() {
                obj.insert("auto_parent_task_id".to_string(), json!(task_id));
            }
        }
        obj.insert("allow_subagents".to_string(), json!(allow_subagents));
        if let Some(version) = policy_version.as_ref() {
            obj.insert("policy_version".to_string(), json!(version));
        }
        if allow_subagents {
            obj.insert(
                "subagent_policy".to_string(),
                json!({
                    "approval_required": subagent_policy.approval_required,
                    "max_depth": subagent_policy.max_depth,
                    "max_tree_spawns": subagent_policy.max_tree_spawns,
                    "budget_monthly_cents": subagent_policy.budget_monthly_cents,
                    "allowed_roles": subagent_policy.allowed_roles,
                }),
            );
        }
    }
    // The server owns the effective runtime composition evidence.  A caller
    // may supply arbitrary metadata, but it cannot choose the digest that is
    // attached to a newly admitted run.
    let composition = super::runtime_composition::current();
    super::runtime_composition::attach_digest(&mut meta_v, &composition);
    let task_policy: Option<SqlxJson<Value>> = match effective_task_id {
        Some(task_id) => {
            sqlx::query_scalar("SELECT step_policy FROM tasks WHERE company_id=$1 AND id=$2")
                .bind(company_id)
                .bind(task_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(|error| {
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({"error": error.to_string()})),
                    )
                })?
        }
        None => None,
    };
    let summary = body
        .summary
        .as_ref()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let binding_value = meta_v.get(HOST_MODEL_BINDING_META_KEY).cloned();
    let model_affinity_declared = model_affinity_declared(&meta_v);
    let active_company_model: Option<String> = if binding_value.is_some() || model_affinity_declared
    {
        sqlx::query_scalar("SELECT model_id FROM company_active_model WHERE company_id=$1")
            .bind(company_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": e.to_string() })),
                )
            })?
    } else {
        None
    };
    let binding_required = matches!(normalized_mode.as_str(), "worker" | "unattended")
        || host_external_system_requires_binding(&ext_sys);
    let mut admitted_provider = None;
    if let Some(value) = binding_value {
        let binding =
            HostModelBinding::parse(&value, active_company_model.as_deref()).map_err(|error| {
                (
                    StatusCode::BAD_REQUEST,
                    Json(json!({
                        "error": "host_model_authority_invalid",
                        "message": error,
                    })),
                )
            })?;
        if !binding_matches_run(&binding, &ext_sys, &meta_v) {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "error": "host_model_binding_run_mismatch",
                    "message": "host model binding source contradicts the run external_system or execution mode",
                })),
            ));
        }
        if binding.source == super::host_model_binding::SOURCE_COMPANY_ADOPTED_FALLBACK
            && !matches!(normalized_mode.as_str(), "worker" | "unattended")
        {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "error": "company_fallback_requires_unattended_mode",
                    "message": "a Company-adopted fallback is permitted only for unattended worker execution; attended host runs must hand off the host-selected model",
                })),
            ));
        }
        admitted_provider = Some(binding.provider.clone());
        binding.attach_to_meta(&mut meta_v);
    } else if model_affinity_declared || binding_required {
        // A bare model/provider pair has no host authority and must not be
        // mistaken for a trusted selection. Callers must send the immutable
        // binding object, even when they are using a Company-adopted fallback.
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "host_model_binding_required",
                "message": "execution requires a host_model_binding attestation; model/provider metadata alone is not authority",
            })),
        ));
    }
    let mut configured_providers: Vec<String> = composition
        .manifest
        .providers
        .iter()
        .filter_map(|provider| provider.get("id").and_then(Value::as_str))
        .map(str::to_owned)
        .collect();
    if let Some(provider) = admitted_provider.as_ref() {
        configured_providers.push(provider.clone());
    }
    let guardrail_contract = super::effective_guardrails::resolve_admission_contract(
        super::effective_guardrails::AdmissionGuardrailEvidence {
            runtime_composition_digest: &composition.digest,
            configured_providers,
            active_runtime_policy: policy_version
                .as_deref()
                .zip(active_policy_document.as_ref()),
            task_id: effective_task_id,
            task_policy: task_policy.as_ref().map(|policy| &policy.0),
            requested_provider: admitted_provider.as_deref(),
        },
    )
    .map_err(|message| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "error": "effective_guardrail_contract_invalid",
                "message": message,
            })),
        )
    })?;
    if let Some(object) = meta_v.as_object_mut() {
        object.insert(
            "effective_guardrail_schema".into(),
            json!(&guardrail_contract.schema),
        );
        object.insert(
            "effective_guardrail_digest".into(),
            json!(&guardrail_contract.digest),
        );
    }
    let meta = SqlxJson(meta_v);
    let row = sqlx::query_as::<_, AgentRunRow>(
        r#"INSERT INTO agent_runs
           (company_id, task_id, company_agent_id, external_run_id, external_system, status, summary, meta)
           VALUES ($1, $2, $3, $4, $5, 'running', $6, $7)
           RETURNING id, company_id, task_id, company_agent_id, external_run_id, external_system, status,
                     started_at::text, finished_at::text, summary, meta"#,
    )
    .bind(company_id)
    .bind(effective_task_id)
    .bind(body.company_agent_id)
    .bind(ext_run.map(|s| s.to_string()))
    .bind(&ext_sys)
    .bind(summary)
    .bind(meta)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    company_os_core::guardrail_contract::seal_effective_guardrails_tx(
        &mut tx,
        company_id,
        row.id,
        &guardrail_contract,
    )
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({
                "error": "effective_guardrail_contract_seal_failed",
                "message": error.to_string(),
            })),
        )
    })?;
    let run_capability_grant = if run_requires_attended_capability(&row) {
        Some(
            issue_attended_run_capability_tx(
                &mut tx,
                company_id,
                &row,
                &actor,
                &governance,
                admission.platform_authority,
            )
            .await?,
        )
    } else {
        None
    };
    // Who launched the run, as admission facts. Recorded in the append-only
    // creation event rather than `meta`, which later updates rewrite.
    let launch_principal =
        super::work_package_governance::principal_identity_ref_tx(&mut tx, company_id, &actor)
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": e.to_string() })),
                )
            })?;
    let launch =
        company_os_core::run_launch::launch_record(&company_os_core::run_launch::LaunchFacts {
            actor: actor.as_str(),
            principal_ref_kind: launch_principal.map(|(kind, _)| kind),
            bootstrap_owner: actor == super::work_package_governance::BOOTSTRAP_OWNER_PRINCIPAL,
            platform_authority: admission.platform_authority,
            surface: row.external_system.as_str(),
            governance: &governance,
        });
    sqlx::query(
        r#"INSERT INTO governance_events
             (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, $2, 'agent_run_created', 'agent_run', $3, $4, 'info', 'system')"#,
    )
    .bind(company_id)
    .bind(&actor)
    .bind(row.id.to_string())
    .bind(SqlxJson(json!({
        "schema": "company_os.agent_run_created.v1",
        "run_id": row.id,
        "task_id": row.task_id,
        "company_agent_id": row.company_agent_id,
        "external_system": row.external_system.as_str(),
        "external_run_id": row.external_run_id.as_deref(),
        "provider": row.meta.0.get("provider"),
        "model": row.meta.0.get("model"),
        "model_source": row.meta.0.get("model_source"),
        "host_model_binding": row.meta.0.get(HOST_MODEL_BINDING_META_KEY),
        "effective_guardrail_schema": guardrail_contract.schema,
        "effective_guardrail_digest": guardrail_contract.digest,
        "launch": launch,
    })))
    .execute(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    tx.commit().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "run": row.public_projection(),
            "run_capability_grant": run_capability_grant,
        })),
    ))
}

async fn get_agent_run(
    State(st): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let run = sqlx::query_as::<_, AgentRunRow>(
        r#"SELECT id, company_id, task_id, company_agent_id, external_run_id, external_system, status,
                  started_at::text, finished_at::text, summary, meta
           FROM agent_runs WHERE id = $1 AND company_id = $2"#,
    )
    .bind(run_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let Some(run) = run else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "run not found" })),
        ));
    };
    let project_id: Option<Uuid> = sqlx::query_scalar(
        "SELECT project_id FROM tasks WHERE company_id=$1 AND id=$2 AND project_id IS NOT NULL",
    )
    .bind(company_id)
    .bind(run.task_id)
    .fetch_optional(pool)
    .await
    .map_err(|error| super::db_err("feedback project", error))?;
    let feedback = sqlx::query_as::<_, FeedbackEventRow>(
        r#"SELECT id, run_id, company_id, step_index, step_external_id, actor, kind, body, created_at::text, spawned_task_id
           FROM run_feedback_events WHERE run_id = $1 AND company_id=$2 ORDER BY created_at"#,
    )
    .bind(run_id)
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let lease = sqlx::query_as::<_, RunLeaseProjection>(
        r#"SELECT run.id AS run_id,run.native_session_id,run.worker_lease_generation,
                  run.worker_lease_expires_at,run.worker_lease_heartbeat_at,
                  (SELECT count(*)::bigint FROM task_events event
                   WHERE event.company_id=run.company_id
                     AND event.task_id=run.task_id
                     AND event.event_type='execution_recovered'
                     AND event.payload->>'run_id'=run.id::text) AS recovery_count
           FROM agent_runs run WHERE run.company_id=$1 AND run.id=$2"#,
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    Ok(Json(
        json!({ "run": public_run_with_lease(run, lease.as_ref()), "feedback": feedback, "project_id":project_id }),
    ))
}

async fn begin_run_verification_read<'a>(
    state: &'a ConsoleState,
    company_id: Uuid,
    headers: &HeaderMap,
) -> Result<sqlx::Transaction<'a, sqlx::Postgres>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = state.company_db else {
        return Err(no_db());
    };
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| super::tenant_context_db_err("run verification transaction", error))?;
    let company_exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM public.companies WHERE id=$1)")
            .bind(company_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|error| super::db_err("run verification company lookup", error))?;
    if !company_exists {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "company not found" })),
        ));
    }
    super::http_ops::require_company_read_principal_tx(&mut tx, company_id, headers).await?;
    Ok(tx)
}

/// Verify the mutable run projection against its immutable lifecycle ledger.
///
/// The route intentionally returns a success-shaped response with
/// `verified=false` when drift is found, matching receipt verification.  A
/// malformed or unavailable replay is surfaced as a conflict and can never be
/// mistaken for a verified run.
async fn verify_agent_run(
    State(state): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let mut tx = begin_run_verification_read(&state, company_id, &headers).await?;
    let run_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.agent_runs WHERE company_id=$1 AND id=$2)",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| super::db_err("run verification lookup", error))?;
    if !run_exists {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "run not found" })),
        ));
    }

    let history_present: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.company_run_lifecycle_events WHERE company_id=$1 AND run_id=$2)",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| super::db_err("run verification history lookup", error))?;
    let lifecycle = if history_present {
        let row = sqlx::query_scalar::<_, SqlxJson<Value>>(
            "SELECT to_jsonb(drift) FROM public.company_run_lifecycle_projection_drift($1,$2) AS drift",
        )
        .bind(company_id)
        .bind(run_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| {
            tracing::error!(
                target: "hsm.company_os.verification",
                %company_id,
                %run_id,
                error = %error,
                "run lifecycle verification query failed"
            );
            (
                StatusCode::CONFLICT,
                Json(json!({
                    "error": "authoritative run verification failed",
                    "code": "run_verification_unavailable",
                })),
            )
        })?;
        row.map(|value| {
            let mut value = value.0;
            if let Value::Object(ref mut object) = value {
                object.insert("history_present".to_owned(), Value::Bool(true));
            }
            value
        })
        .unwrap_or_else(|| {
            // `history_present` was just confirmed true by the EXISTS check
            // above; a `None` row here means the projection function itself
            // returned nothing for a run with real lifecycle history, which is
            // a distinct failure from "no history at all" and must not be
            // reported as one.
            json!({
                "run_id": run_id,
                "aggregate_version": Value::Null,
                "projected_snapshot": Value::Null,
                "replayed_snapshot": Value::Null,
                "history_present": true,
                "has_drift": true,
                "drift_kind": "history_projection_missing",
            })
        })
    } else {
        json!({
            "run_id": run_id,
            "aggregate_version": Value::Null,
            "projected_snapshot": Value::Null,
            "replayed_snapshot": Value::Null,
            "history_present": false,
            "has_drift": true,
            "drift_kind": "history_missing",
        })
    };

    let has_drift = lifecycle
        .get("has_drift")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let drift_kind = lifecycle
        .get("drift_kind")
        .and_then(Value::as_str)
        .unwrap_or("verification_invalid");
    let response = json!({
        "schema": "hsm.company_os.run_verification.v1",
        "company_id": company_id,
        "run_id": run_id,
        "verification_supported": true,
        "verified": !has_drift,
        "has_drift": has_drift,
        "drift_kind": drift_kind,
        "aggregate_version": lifecycle.get("aggregate_version"),
        "evidence": { "lifecycle": lifecycle },
    });
    tx.commit()
        .await
        .map_err(|error| super::db_err("run verification commit", error))?;
    Ok(Json(redact_value(&response)))
}

async fn resume_agent_run(
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ResumeRunBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let claim_id = body.claim_id.trim();
    if claim_id.is_empty() || claim_id.len() > 256 {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "resume claim_id is missing or too long" })),
        ));
    }
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };

    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": error.to_string() })),
            )
        })?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, _governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;

    let Some((source_task_id, status, SqlxJson(mut meta))) =
        sqlx::query_as::<_, (Option<Uuid>, String, SqlxJson<Value>)>(
            "SELECT task_id,status,meta FROM agent_runs WHERE id=$1 AND company_id=$2 FOR UPDATE",
        )
        .bind(run_id)
        .bind(company_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": error.to_string() })),
            )
        })?
    else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "run not found" })),
        ));
    };
    if source_task_id != Some(body.task_id) {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": "resume_task_binding_mismatch",
                "run_id": run_id,
                "requested_task_id": body.task_id,
                "source_task_id": source_task_id,
            })),
        ));
    }
    let object = meta.as_object_mut().ok_or_else(|| {
        (
            StatusCode::CONFLICT,
            Json(json!({ "error": "agent run metadata is not an object" })),
        )
    })?;
    let existing = object
        .get("resume_claim")
        .and_then(Value::as_object)
        .cloned();
    let existing_claim_id = existing
        .as_ref()
        .and_then(|claim| claim.get("claim_id"))
        .and_then(Value::as_str);
    if existing_claim_id.is_some_and(|existing| existing != claim_id) {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({ "error": "run already has a different resume claim" })),
        ));
    }

    let phase = match body.phase {
        ResumePhase::Claim => {
            if existing.is_none() && !matches!(status.as_str(), "waiting" | "error" | "deferred") {
                return Err((
                    StatusCode::CONFLICT,
                    Json(json!({
                        "error": "run is not resumable",
                        "status": status,
                    })),
                ));
            }
            let existing_state = existing
                .as_ref()
                .and_then(|claim| claim.get("state"))
                .and_then(Value::as_str);
            if existing_state == Some("completed") || existing_state == Some("dispatching") {
                let response = json!({
                    "ok": true,
                    "run_id": run_id,
                    "task_id": body.task_id,
                    "state": existing_state,
                    "replacement_run_id": existing
                        .as_ref()
                        .and_then(|claim| claim.get("replacement_run_id")),
                });
                tx.commit().await.map_err(|error| {
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({ "error": error.to_string() })),
                    )
                })?;
                return Ok(Json(response));
            }
            object.insert(
                "resume_claim".into(),
                json!({
                    "claim_id": claim_id,
                    "state": "dispatching",
                    "task_id": body.task_id,
                    "source_run_id": run_id,
                    "claimed_by": actor,
                    "claimed_at": chrono::Utc::now().to_rfc3339(),
                }),
            );
            "claimed"
        }
        ResumePhase::Complete => {
            let Some(existing) = existing else {
                return Err((
                    StatusCode::CONFLICT,
                    Json(json!({ "error": "resume claim is missing" })),
                ));
            };
            // A completed claim is an idempotent replay. Return its recorded
            // replacement without revalidating caller-supplied input or
            // requiring the successor row to remain present.
            if existing.get("state").and_then(Value::as_str) == Some("completed") {
                let response = json!({
                    "ok": true,
                    "run_id": run_id,
                    "task_id": body.task_id,
                    "state": "completed",
                    "replacement_run_id": existing.get("replacement_run_id"),
                });
                tx.commit().await.map_err(|error| {
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({ "error": error.to_string() })),
                    )
                })?;
                return Ok(Json(response));
            }
            let Some(replacement_run_id) = body.replacement_run_id else {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": "replacement_run_id is required to complete resume" })),
                ));
            };
            if replacement_run_id == run_id {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Json(json!({
                        "error": "replacement_run_id must name a different run than the one being resumed",
                    })),
                ));
            }
            let replacement_exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM agent_runs WHERE id=$1 AND company_id=$2)",
            )
            .bind(replacement_run_id)
            .bind(company_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|error| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": error.to_string() })),
                )
            })?;
            if !replacement_exists {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": "replacement_run_id not found in company" })),
                ));
            }
            let mut claim = existing.clone();
            claim.insert("state".into(), json!("completed"));
            claim.insert("replacement_run_id".into(), json!(replacement_run_id));
            claim.insert(
                "completed_at".into(),
                json!(chrono::Utc::now().to_rfc3339()),
            );
            object.insert("resume_claim".into(), Value::Object(claim));
            object.insert("loop_state".into(), json!("resumed"));
            object.insert("resumed_into_run_id".into(), json!(replacement_run_id));
            object.insert("pending_approval_checkpoint".into(), Value::Null);
            "completed"
        }
        ResumePhase::Reconcile => {
            let Some(existing) = existing else {
                return Err((
                    StatusCode::CONFLICT,
                    Json(json!({ "error": "resume claim is missing" })),
                ));
            };
            let mut claim = existing.clone();
            claim.insert("state".into(), json!("reconcile_required"));
            claim.insert(
                "reason".into(),
                json!(body.reason.as_deref().unwrap_or("resume dispatch failed")),
            );
            claim.insert(
                "reconciled_at".into(),
                json!(chrono::Utc::now().to_rfc3339()),
            );
            object.insert("resume_claim".into(), Value::Object(claim));
            "reconcile_required"
        }
    };

    let completed = phase == "completed";
    sqlx::query(
        "UPDATE agent_runs SET status=CASE WHEN $3 THEN 'cancelled' ELSE status END, finished_at=CASE WHEN $3 THEN COALESCE(finished_at,NOW()) ELSE finished_at END, meta=$4 WHERE id=$1 AND company_id=$2",
    )
    .bind(run_id)
    .bind(company_id)
    .bind(completed)
    .bind(SqlxJson(meta.clone()))
    .execute(&mut *tx)
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    sqlx::query(
        r#"INSERT INTO governance_events
             (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, $2, 'agent_run_resume', 'agent_run', $3, $4, 'info', 'system')"#,
    )
    .bind(company_id)
    .bind(&actor)
    .bind(run_id.to_string())
    .bind(SqlxJson(json!({
        "schema": "company_os.agent_run_resume.v1",
        "run_id": run_id,
        "task_id": body.task_id,
        "claim_id": claim_id,
        "phase": phase,
        "replacement_run_id": body.replacement_run_id,
        "reason": body.reason,
    })))
    .execute(&mut *tx)
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok(Json(json!({
        "ok": true,
        "run_id": run_id,
        "task_id": body.task_id,
        "state": phase,
        "replacement_run_id": body.replacement_run_id,
    })))
}

async fn patch_agent_run(
    State(st): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<PatchRunBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let status_upd = if let Some(ref s) = body.status {
        Some(
            normalize_public_run_mutation_status(s)
                .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))))?
                .to_string(),
        )
    } else {
        None
    };
    let expected_status = if let Some(ref s) = body.expected_status {
        Some(
            normalize_public_run_mutation_status(s)
                .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))))?
                .to_string(),
        )
    } else {
        None
    };
    let summary_upd = body
        .summary
        .as_ref()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let meta_upd = body.meta.as_ref().map(sanitize_agent_run_meta_patch);
    let reported_failure = body
        .failure
        .as_ref()
        .map(RunFailure::reported)
        .transpose()
        .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))))?
        .map(|mut failure| {
            failure.detail = failure.detail.as_deref().map(redact_text);
            failure
        });
    let finished = body.finished_at.unwrap_or(false);
    let requested_mutation =
        status_upd.is_some() || summary_upd.is_some() || meta_upd.is_some() || finished;

    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, _) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let current: Option<(Option<Uuid>, String, SqlxJson<Value>)> = sqlx::query_as(
        "SELECT task_id,status,meta FROM agent_runs WHERE id=$1 AND company_id=$2 FOR UPDATE",
    )
    .bind(run_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let Some((task_id, current_status, current_meta)) = current else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "run not found" })),
        ));
    };
    // A failure is recorded only on the transition into `error`/`cancelled`,
    // so an idempotent retry that omits `failure` cannot erase the reason.
    let failure = status_upd
        .as_deref()
        .filter(|status| *status != current_status.as_str())
        .and_then(|status| run_failure::failure_for_transition(status, reported_failure));
    let meta_upd = with_failure_meta(meta_upd, failure.as_ref());
    let observational = current_meta
        .0
        .get("task_lifecycle_authority")
        .and_then(Value::as_str)
        == Some("none")
        && current_meta
            .0
            .get("result_classification")
            .and_then(Value::as_str)
            == Some("observational_nonterminal");
    if task_id.is_some() && !observational && requested_mutation {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error":"generic agent-run PATCH cannot mutate a canonical task-bound run; use its canonical execution lane",
                "code":"task_bound_run_lifecycle_writer_forbidden",
                "current_status":current_status,
            })),
        ));
    }
    if task_id.is_some() && observational && requested_mutation && current_status != "running" {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error":"observational task-bound runs are immutable after leaving running",
                "code":"observational_run_terminal_transition_invalid",
                "current_status":current_status,
            })),
        ));
    }
    if task_id.is_some()
        && observational
        && (status_upd.is_some() || finished)
        && (current_status != "running"
            || !matches!(
                status_upd.as_deref(),
                Some("success" | "error" | "cancelled")
            )
            || expected_status.as_deref() != Some("running")
            || !finished)
    {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error":"observational task-bound runs may only finalize once from running with compare-and-set",
                "code":"observational_run_terminal_transition_invalid",
                "current_status":current_status,
            })),
        ));
    }

    let row = sqlx::query_as::<_, AgentRunRow>(
        r#"UPDATE agent_runs SET
            status = COALESCE($3, status),
            summary = COALESCE($4, summary),
            meta = CASE WHEN $5::jsonb IS NULL THEN meta ELSE meta || $5::jsonb END,
            finished_at = CASE WHEN $6 THEN COALESCE(finished_at, NOW()) ELSE finished_at END
           WHERE id = $1 AND company_id = $2
             AND ($7::text IS NULL OR status = $7)
           RETURNING id, company_id, task_id, company_agent_id, external_run_id, external_system, status,
                     started_at::text, finished_at::text, summary, meta"#,
    )
    .bind(run_id)
    .bind(company_id)
    .bind(status_upd.as_deref())
    .bind(summary_upd.as_deref())
    .bind(meta_upd.as_ref())
    .bind(finished)
    .bind(expected_status.as_deref())
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let Some(row) = row else {
        if expected_status.is_some() {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({ "error": "agent run status changed" })),
            ));
        }
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "run not found" })),
        ));
    };
    sqlx::query(
        r#"INSERT INTO governance_events
             (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, $2, 'agent_run_updated', 'agent_run', $3, $4, 'info', 'system')"#,
    )
    .bind(company_id)
    .bind(&actor)
    .bind(row.id.to_string())
    .bind(SqlxJson(json!({
        "schema": "company_os.agent_run_updated.v1",
        "run_id": row.id,
        "status": row.status.as_str(),
        "finished": finished,
        "expected_status": expected_status.as_deref(),
        "fields": {
            "status": status_upd.is_some(),
            "summary": summary_upd.is_some(),
            "meta": meta_upd.is_some(),
        },
    })))
    .execute(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    tx.commit().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    if matches!(row.status.as_str(), "success" | "error" | "cancelled") {
        // A settled run's model-provider session credentials die now, not at
        // their expiry.
        let revoked = super::session_gateway::issuer().revoke_run(row.id);
        if revoked > 0 {
            tracing::info!(
                target: "hsm_worker_receipts",
                %company_id, run_id = %row.id, revoked,
                "session credentials revoked at run settlement"
            );
        }
    }
    if matches!(row.status.as_str(), "error" | "cancelled") || finished {
        // Best-effort telemetry: the run update already committed above, so a
        // failure here must not fail the request, but it must not vanish
        // silently either.
        if let Err(error) = self_improvement::record_failure_event(
            pool,
            company_id,
            self_improvement::FailureInput {
                run_id: Some(row.id),
                task_id: row.task_id,
                company_agent_id: row.company_agent_id,
                status: &row.status,
                summary: row.summary.as_deref(),
                meta: Some(&row.meta.0),
                source: "run_terminal",
            },
        )
        .await
        {
            tracing::warn!(
                target: "hsm.company_os.self_improvement",
                %company_id,
                run_id = %row.id,
                error = %error,
                "failed to record terminal run failure event for self-improvement"
            );
        }
    }
    if let Some(failure) = &failure {
        route_run_failure_to_papercuts(
            pool,
            company_id,
            row.id,
            row.task_id,
            &row.external_system,
            &row.status,
            failure,
            &actor,
        )
        .await;
    }
    Ok(Json(json!({ "run": row.public_projection() })))
}

async fn post_run_feedback(
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<FeedbackBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let text = body.body.trim();
    if text.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "body required" })),
        ));
    }
    let kind = body
        .kind
        .as_deref()
        .map(normalize_feedback_kind)
        .transpose()
        .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))))?
        .unwrap_or("comment")
        .to_string();

    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": error.to_string() })),
            )
        })?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, _) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let feedback_id: Option<Uuid> =
        sqlx::query_scalar("SELECT company_runtime_append_run_feedback($1,$2,$3,$4,$5,$6,$7)")
            .bind(company_id)
            .bind(run_id)
            .bind(body.step_index)
            .bind(
                body.step_external_id
                    .as_ref()
                    .map(|value| value.trim())
                    .filter(|value| !value.is_empty()),
            )
            .bind(&actor)
            .bind(&kind)
            .bind(text)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": e.to_string() })),
                )
            })?;
    let Some(feedback_id) = feedback_id else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "run not found" })),
        ));
    };
    let row = sqlx::query_as::<_, FeedbackEventRow>(
        r#"SELECT id,run_id,company_id,step_index,step_external_id,actor,kind,body,
                  created_at::text,spawned_task_id
             FROM run_feedback_events
            WHERE company_id=$1 AND id=$2"#,
    )
    .bind(company_id)
    .bind(feedback_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    if kind == "blocker" {
        feedback_learning::derive_for_published_run_tx(&mut tx, company_id, run_id)
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": e.to_string() })),
                )
            })?;
    }

    sqlx::query(
        r#"INSERT INTO governance_events
             (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, $2, 'run_feedback_recorded', 'agent_run', $3, $4, 'info', 'system')"#,
    )
    .bind(company_id)
    .bind(&actor)
    .bind(run_id.to_string())
    .bind(SqlxJson(json!({
        "schema": "company_os.run_feedback_recorded.v1",
        "run_id": run_id,
        "feedback_event_id": feedback_id,
        "step_index": body.step_index,
        "step_external_id": body.step_external_id,
        "kind": kind,
    })))
    .execute(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    tx.commit().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    Ok((StatusCode::CREATED, Json(json!({ "event": row }))))
}

async fn post_promote_feedback_to_task(
    State(st): State<ConsoleState>,
    Path((company_id, run_id, event_id)): Path<(Uuid, Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<PromoteBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let title = body.title.trim().to_string();
    if title.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "title required" })),
        ));
    }

    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;

    let event_ok: Option<(Uuid,)> = sqlx::query_as(
        r#"SELECT id FROM run_feedback_events
           WHERE id = $1 AND run_id = $2 AND company_id = $3 AND spawned_task_id IS NULL"#,
    )
    .bind(event_id)
    .bind(run_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    if event_ok.is_none() {
        let _ = tx.rollback().await;
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "feedback event not found, wrong run, or already promoted" })),
        ));
    }

    let coaching = if body.coach_project {
        let human = super::tool_call_approvals::active_human_decider_authority_tx(
            &mut tx,
            company_id,
            &actor,
            &governance,
        )
        .await
        .map_err(|error| super::db_err("project coaching authority", error))?
        .ok_or_else(|| {
            (
                StatusCode::FORBIDDEN,
                Json(json!({"error":"Project coaching requires an active human membership"})),
            )
        })?;
        if body
            .owner_persona
            .as_deref()
            .is_none_or(|persona| persona.trim().is_empty())
        {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"Select a persona for project coaching"})),
            ));
        }
        let project: Uuid = sqlx::query_scalar(
            "SELECT t.project_id FROM agent_runs r
               JOIN tasks t ON t.company_id=r.company_id AND t.id=r.task_id
               JOIN run_feedback_events f ON f.company_id=r.company_id AND f.run_id=r.id
              WHERE r.company_id=$1 AND r.id=$2 AND f.id=$3 AND f.kind='correction'
                AND octet_length(f.body)<=4096 AND t.project_id IS NOT NULL",
        ).bind(company_id).bind(run_id).bind(event_id).fetch_optional(&mut *tx).await
            .map_err(|error|super::db_err("project coaching source",error))?
            .ok_or_else(||(StatusCode::BAD_REQUEST,Json(json!({"error":"Project coaching requires a correction of at most 4096 bytes from a project task"}))))?;
        Some((project, human.membership_id))
    } else {
        None
    };

    let display_n = next_task_display_number_tx(&mut tx, company_id)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;

    let ws_json = workspace_attachment_paths_json(body.workspace_attachment_paths.clone());
    let caps_json = normalize_capability_refs(body.capability_refs.clone())
        .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))))?;

    let priority = body.priority.unwrap_or(0);

    let row = sqlx::query_as::<_, TaskRow>(
        r#"INSERT INTO tasks
           (company_id, primary_goal_id, project_id, goal_ancestry, title, specification,
            workspace_attachment_paths, capability_refs, owner_persona, checked_out_by,
            parent_task_id, spawned_by_rule_id, display_number, priority,
            source_run_id, source_feedback_event_id)
           VALUES ($1, NULL, NULL, $2, $3, $4, $5, $6, $7, $7, NULL, NULL, $8, $9, $10, $11)
           RETURNING id, company_id, primary_goal_id, project_id, goal_ancestry, title, specification, workspace_attachment_paths, capability_refs, state,
                     owner_persona, parent_task_id, spawned_by_rule_id, checked_out_by, checked_out_until, priority, display_number, requires_human, due_at, blocked_by_task_id, created_at::text"#,
    )
    .bind(company_id)
    .bind(SqlxJson(json!([])))
    .bind(&title)
    .bind(&body.specification)
    .bind(SqlxJson(ws_json))
    .bind(SqlxJson(caps_json))
    .bind(&body.owner_persona)   // $7 — sets both owner_persona and checked_out_by
    .bind(display_n)
    .bind(priority)
    .bind(run_id)
    .bind(event_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    super::human_preferences::bind_task_subject_tx(&mut tx, company_id, row.id, None, &governance)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;

    let feedback_bound: bool =
        sqlx::query_scalar("SELECT company_runtime_bind_feedback_spawned_task($1,$2,$3,$4)")
            .bind(company_id)
            .bind(run_id)
            .bind(event_id)
            .bind(row.id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": e.to_string() })),
                )
            })?;
    if !feedback_bound {
        let _ = tx.rollback().await;
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "feedback event not found, wrong run, or already promoted" })),
        ));
    }

    sqlx::query(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1, $2, 'task_created', 'task', $3, $4, 'info')"#,
    )
    .bind(company_id)
    .bind(&actor)
    .bind(row.id.to_string())
    .bind(SqlxJson(json!({
        "title": row.title,
        "owner_persona": row.owner_persona,
        "source": "run_feedback_promote",
        "coach_project_id": coaching.map(|(project,_)|project),
        "coach_membership_id": coaching.map(|(_,membership)|membership),
        "run_id": run_id,
        "feedback_event_id": event_id,
    })))
    .execute(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    tx.commit().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "task": row,
            "coach_project": coaching.is_some(),
            "run_id": run_id,
            "feedback_event_id": event_id,
        })),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Seed an owner principal plus the admission the central middleware would have inserted, so a
    /// handler that now revalidates inside its own transaction runs against a real identity.
    async fn seed_admission(
        pool: &sqlx::PgPool,
        company_id: Uuid,
        name: &str,
    ) -> (HeaderMap, super::super::http_api::VerifiedMutationAdmission) {
        let principal_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'owner','active') ON CONFLICT(company_id,name) DO UPDATE SET status='active' RETURNING id",
        )
        .bind(company_id)
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap();
        let raw = format!("hsmp_admission_{name}_{company_id}");
        sqlx::query(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,$2,$3,'test','company_agent',$4) ON CONFLICT (token_hash) DO NOTHING",
        )
        .bind(company_id)
        .bind(name)
        .bind(super::super::work_package_governance::hash_principal_token(&raw))
        .bind(principal_id)
        .execute(pool)
        .await
        .unwrap();
        // tbh.1 fail-closed default: a live token is not authority on its own.
        let grantor_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'delegation-root','owner','active') ON CONFLICT(company_id,name) DO UPDATE SET status='active', role='owner' RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,
                grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES ($1,'delegation-root',$2,$3,now()+interval '1 hour',
                       'company_agent',$4,'company_agent',$5)
               ON CONFLICT DO NOTHING"#,
        )
        .bind(company_id)
        .bind(name)
        .bind(super::super::work_package_governance::SCOPE_TASKS)
        .bind(grantor_id)
        .bind(principal_id)
        .execute(pool)
        .await
        .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            raw.parse().unwrap(),
        );
        (
            headers,
            super::super::http_api::VerifiedMutationAdmission {
                company_id,
                actor: name.to_string(),
                platform_authority: false,
            },
        )
    }

    mod auto_parent_close_tests;
    mod canonical_running_reconciliation_tests;
    mod pending_feedback_tests;
    mod run_failure_tests;
    mod verification_tests;
    mod worker_dispatch_lifecycle_tests;

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn resume_claims_are_task_bound_and_reconcile_before_replay(pool: sqlx::PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('resume-recovery-fixture','Resume recovery fixture') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'resume task','open',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,status,external_system,meta) VALUES($1,$2,'waiting','operator-chat',$3) RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .bind(SqlxJson(json!({"skill":"operator-chat","loop_state":"waiting_elicitation","execution_mode":"llm_simulated","task_lifecycle_authority":"none","result_classification":"observational_nonterminal"})))
        .fetch_one(&pool)
        .await
        .unwrap();
        // `ResumePhase::Complete` now requires the replacement run to be a
        // real row in this company, so seed one instead of a bare random id.
        let replacement_run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,status,external_system,meta) VALUES($1,$2,'running','operator-chat',$3) RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .bind(SqlxJson(json!({"skill":"operator-chat","execution_mode":"llm_simulated","task_lifecycle_authority":"none","result_classification":"observational_nonterminal"})))
        .fetch_one(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-resume-recovery-fixture"),
            Some(pool.clone()),
        );
        let (headers, admission) = seed_admission(&pool, company_id, "resume-operator").await;

        let mismatch = resume_agent_run(
            State(state.clone()),
            headers.clone(),
            Path((company_id, run_id)),
            Extension(admission.clone()),
            Json(ResumeRunBody {
                task_id: Uuid::new_v4(),
                claim_id: "resume:fixture".into(),
                phase: ResumePhase::Claim,
                replacement_run_id: None,
                reason: None,
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(mismatch.0, StatusCode::CONFLICT);
        assert_eq!(mismatch.1 .0["error"], "resume_task_binding_mismatch");

        let claim = resume_agent_run(
            State(state.clone()),
            headers.clone(),
            Path((company_id, run_id)),
            Extension(admission.clone()),
            Json(ResumeRunBody {
                task_id,
                claim_id: "resume:fixture".into(),
                phase: ResumePhase::Claim,
                replacement_run_id: None,
                reason: None,
            }),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(claim["state"], "claimed");

        let competing_claim = resume_agent_run(
            State(state.clone()),
            headers.clone(),
            Path((company_id, run_id)),
            Extension(admission.clone()),
            Json(ResumeRunBody {
                task_id,
                claim_id: "resume:other".into(),
                phase: ResumePhase::Claim,
                replacement_run_id: None,
                reason: None,
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(competing_claim.0, StatusCode::CONFLICT);

        let reconciled = resume_agent_run(
            State(state.clone()),
            headers.clone(),
            Path((company_id, run_id)),
            Extension(admission.clone()),
            Json(ResumeRunBody {
                task_id,
                claim_id: "resume:fixture".into(),
                phase: ResumePhase::Reconcile,
                replacement_run_id: None,
                reason: Some("worker dispatch failed".into()),
            }),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(reconciled["state"], "reconcile_required");

        let replay_claim = resume_agent_run(
            State(state.clone()),
            headers.clone(),
            Path((company_id, run_id)),
            Extension(admission.clone()),
            Json(ResumeRunBody {
                task_id,
                claim_id: "resume:fixture".into(),
                phase: ResumePhase::Claim,
                replacement_run_id: None,
                reason: None,
            }),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(replay_claim["state"], "claimed");

        let completed = resume_agent_run(
            State(state),
            headers,
            Path((company_id, run_id)),
            Extension(admission),
            Json(ResumeRunBody {
                task_id,
                claim_id: "resume:fixture".into(),
                phase: ResumePhase::Complete,
                replacement_run_id: Some(replacement_run_id),
                reason: None,
            }),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(completed["state"], "completed");
        assert_eq!(completed["replacement_run_id"], json!(replacement_run_id));

        let (status, meta): (String, SqlxJson<Value>) =
            sqlx::query_as("SELECT status,meta FROM agent_runs WHERE id=$1")
                .bind(run_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(status, "cancelled");
        assert_eq!(meta.0["resume_claim"]["state"], "completed");
        assert_eq!(meta.0["resumed_into_run_id"], json!(replacement_run_id));
    }

    #[test]
    fn agent_run_waiting_status_is_canonical() {
        assert_eq!(normalize_run_status("waiting"), Ok("waiting"));
        assert_eq!(normalize_run_status(" WAITING "), Ok("waiting"));
    }

    #[test]
    fn agent_run_settlement_pending_status_is_canonical() {
        assert_eq!(
            normalize_run_status("settlement_pending"),
            Ok("settlement_pending")
        );
        assert_eq!(
            normalize_run_status(" SETTLEMENT_PENDING "),
            Ok("settlement_pending")
        );
        assert!(normalize_public_run_mutation_status("settlement_pending").is_err());
    }

    #[test]
    fn agent_run_deferred_status_is_canonical_but_not_publicly_settable() {
        assert_eq!(normalize_run_status("deferred"), Ok("deferred"));
        assert_eq!(normalize_run_status(" DEFERRED "), Ok("deferred"));
        // Parking is owned by the sensor lane, which also writes the durable
        // resume condition. A public caller setting `deferred` alone would park
        // a run that no poller can ever clear.
        assert!(normalize_public_run_mutation_status("deferred").is_err());
    }

    #[test]
    fn unattended_execution_mode_is_admitted_for_explicit_fallback_policy() {
        assert_eq!(normalize_execution_mode(" unattended "), Ok("unattended"));
    }

    #[test]
    fn host_harness_aliases_require_an_immutable_binding() {
        assert!(host_external_system_requires_binding("claude_harness"));
        assert!(host_external_system_requires_binding("codex_host"));
        assert!(host_external_system_requires_binding("zeron_desktop"));
        assert!(host_external_system_requires_binding("companyos-terminal"));
        assert!(!host_external_system_requires_binding("operator-chat"));
    }

    #[test]
    fn only_attended_execution_lanes_receive_a_run_capability() {
        let mut run = AgentRunRow {
            id: Uuid::new_v4(),
            company_id: Uuid::new_v4(),
            task_id: None,
            company_agent_id: None,
            external_run_id: Some("terminal-test".into()),
            external_system: "companyos-terminal".into(),
            status: "running".into(),
            started_at: String::new(),
            finished_at: None,
            summary: None,
            meta: SqlxJson(json!({"execution_mode":"worker"})),
        };
        assert!(run_requires_attended_capability(&run));
        run.meta.0["execution_mode"] = json!("pending");
        assert!(!run_requires_attended_capability(&run));
        run.meta.0["execution_mode"] = json!("unattended");
        assert!(run_requires_attended_capability(&run));
        run.external_system = "omp".into();
        assert!(!run_requires_attended_capability(&run));
        run.external_system = "zeron-desktop".into();
        assert!(run_requires_attended_capability(&run));
    }

    #[test]
    fn run_patch_cannot_rewrite_the_admitted_model_affinity_snapshot() {
        let sanitized = sanitize_agent_run_meta_patch(&json!({
            "receipt": "turn_nonterminal",
            "model": "other/model",
            "model_source": "ledger_adopted",
            "allow_subagents": true,
            "subagent_policy": {"max_depth": 8},
            "policy_version": "forged-v2",
            "request_allow_subagents": true
        }));
        assert_eq!(sanitized.0["receipt"], "turn_nonterminal");
        assert!(sanitized.0.get("model").is_none());
        assert!(sanitized.0.get("model_source").is_none());
        assert!(sanitized.0.get("allow_subagents").is_none());
        assert!(sanitized.0.get("subagent_policy").is_none());
        assert!(sanitized.0.get("policy_version").is_none());
        assert!(sanitized.0.get("request_allow_subagents").is_none());
    }

    #[test]
    fn every_model_affinity_field_requires_host_authority() {
        for key in [
            "model",
            "provider",
            "model_source",
            "requested_model",
            "effective_model",
            "fallback_reason",
        ] {
            let mut meta = json!({});
            meta.as_object_mut()
                .expect("object metadata")
                .insert(key.to_string(), json!("claimed"));
            assert!(model_affinity_declared(&meta), "{key}");
        }
        assert!(!model_affinity_declared(
            &json!({ "runtime_surface": "codex" })
        ));
    }

    #[test]
    fn idempotent_retries_reject_a_different_binding_but_allow_metadata_omission() {
        let stored = json!({
            "host_model_binding": {
                "schema": "hsm.company_os.host_model_binding.v1",
                "provider": "codex",
                "model": "codex/gpt-5",
            }
        });
        assert!(!idempotent_binding_conflicts(None, &stored));
        assert!(!idempotent_binding_conflicts(
            Some(&json!({
                "host_model_binding": {
                    "schema": "hsm.company_os.host_model_binding.v1",
                    "provider": "codex",
                    "model": "codex/gpt-5",
                }
            })),
            &stored
        ));
        assert!(idempotent_binding_conflicts(
            Some(&json!({
                "host_model_binding": {
                    "schema": "hsm.company_os.host_model_binding.v1",
                    "provider": "claude",
                    "model": "claude/opus",
                }
            })),
            &stored
        ));
    }

    #[test]
    fn settlement_pending_public_projection_masks_result_and_sensitive_metadata() {
        let run_id = Uuid::new_v4();
        let company_id = Uuid::new_v4();
        let task_id = Uuid::new_v4();
        let projected = AgentRunRow {
            id: run_id,
            company_id,
            task_id: Some(task_id),
            company_agent_id: None,
            external_run_id: Some("external-secret-id".into()),
            external_system: "hsm".into(),
            status: "settlement_pending".into(),
            started_at: "2026-07-26T00:00:00Z".into(),
            finished_at: Some("2026-07-26T00:01:00Z".into()),
            summary: Some("withheld completion result".into()),
            meta: SqlxJson(json!({
                "execution_mode":"worker",
                "task_lifecycle_authority":"canonical",
                "result_classification":"authoritative",
                "dispatch_generation":"generation-safe",
                "execution_backend":"native_hermes",
                "pending_completion_note":"withheld completion result",
                "external_adapter":{"token":"secret"},
                "caller_secret":"do not project",
            })),
        }
        .public_projection();

        assert_eq!(projected.id, run_id);
        assert_eq!(projected.company_id, company_id);
        assert_eq!(projected.task_id, Some(task_id));
        assert_eq!(projected.status, "settlement_pending");
        assert_eq!(projected.summary, None);
        assert_eq!(projected.finished_at, None);
        assert_eq!(projected.meta.0["execution_mode"], "worker");
        assert_eq!(projected.meta.0["task_lifecycle_authority"], "canonical");
        assert_eq!(projected.meta.0["dispatch_generation"], "generation-safe");
        assert_eq!(projected.meta.0["execution_backend"], "hsm_native_worker");
        assert_eq!(projected.meta.0["external_close_required"], true);
        assert_eq!(projected.meta.0["result_withheld_until_settlement"], true);
        assert!(projected.meta.0.get("result_classification").is_none());
        assert!(projected.meta.0.get("pending_completion_note").is_none());
        assert!(projected.meta.0.get("external_adapter").is_none());
        assert!(projected.meta.0.get("caller_secret").is_none());
    }

    #[test]
    fn ordinary_and_terminal_observational_public_projections_retain_fields() {
        for status in ["running", "success", "error", "cancelled"] {
            let row = AgentRunRow {
                id: Uuid::new_v4(),
                company_id: Uuid::new_v4(),
                task_id: Some(Uuid::new_v4()),
                company_agent_id: None,
                external_run_id: Some(format!("observational-{status}")),
                external_system: "operator-chat".into(),
                status: status.into(),
                started_at: "2026-07-26T00:00:00Z".into(),
                finished_at: (status != "running").then(|| "2026-07-26T00:01:00Z".into()),
                summary: Some(format!("public {status} result")),
                meta: SqlxJson(json!({
                    "task_lifecycle_authority":"none",
                    "result_classification":"observational_nonterminal",
                    "caller_result":"public",
                })),
            };
            let projected = row.clone().public_projection();
            assert_eq!(projected.summary, row.summary, "status={status}");
            assert_eq!(projected.finished_at, row.finished_at, "status={status}");
            assert_eq!(projected.meta, row.meta, "status={status}");
        }
    }

    #[test]
    fn native_execution_envelope_projects_only_integrity_and_policy_evidence() {
        let projected = AgentRunRow {
            id: Uuid::new_v4(),
            company_id: Uuid::new_v4(),
            task_id: Some(Uuid::new_v4()),
            company_agent_id: None,
            external_run_id: None,
            external_system: "hsm".into(),
            status: "running".into(),
            started_at: "2026-07-30T00:00:00Z".into(),
            finished_at: None,
            summary: None,
            meta: SqlxJson(json!({
                "execution_envelope_digest":"sha256:envelope",
                "execution_envelope":{
                    "schema":"company_os.native_worker_execution_envelope.v1",
                    "runtime_surface":"console",
                    "context_digest":"sha256:context",
                    "prompt_digest":"sha256:prompt",
                    "worker_lane":"restricted",
                    "execution_backend":"native_hermes",
                    "skill_slug":"private-skill",
                    "risk_level":"high",
                    "ralph_iterations":2,
                    "high_risk":true,
                    "budget_agent_id":Uuid::new_v4(),
                    "approval_snapshot":{"requires_human":false},
                    "prompt_raw":"secret prompt and context",
                    "base_task":"secret task",
                    "context_prefix":"secret context",
                }
            })),
        }
        .public_projection();

        assert!(projected.meta.0.get("execution_envelope").is_none());
        let evidence = &projected.meta.0["execution_envelope_evidence"];
        assert_eq!(evidence["envelope_digest"], "sha256:envelope");
        assert_eq!(evidence["prompt_digest"], "sha256:prompt");
        assert_eq!(evidence["redacted"], true);
        assert!(evidence.get("prompt_raw").is_none());
        assert!(!projected.meta.0.to_string().contains("secret"));
    }

    // Static text guard, not a behavioral test: this only greps the source for
    // the exact SQL fragment and cannot detect a wrong bound parameter or an
    // unreachable branch. It catches an accidental deletion/edit of the
    // fragment across its call sites, nothing about runtime behavior.
    #[test]
    fn agent_run_waiting_status_is_visible_in_every_operator_inbox_query() {
        let source = include_str!("agent_runs.rs");
        // Cut at the test MODULE, not the first `#[cfg(test)]` attribute: this
        // file also has test-only helper fns marked `#[cfg(test)]` far above the
        // module, and splitting on the bare attribute silently truncates
        // "production" to the text before the first helper — making these
        // guards pass or fail on the wrong slice of the file.
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("production source");
        assert_eq!(
            production
                .matches("ar.status IN ('waiting', 'error', 'cancelled')")
                .count(),
            4
        );
        assert!(!production.contains("ar.status IN ('error', 'cancelled')"));
    }

    // Static text guard, not a behavioral test: this only greps the source for
    // the CAS clause and error string and cannot detect a wrong parameter
    // binding (e.g. `$7` bound to the wrong value) or an unreachable conflict
    // branch. It catches accidental deletion/edit of that text, nothing about
    // runtime behavior.
    #[test]
    fn agent_run_patch_supports_compare_and_set_status_updates() {
        let source = include_str!("agent_runs.rs");
        // Cut at the test MODULE, not the first `#[cfg(test)]` attribute: this
        // file also has test-only helper fns marked `#[cfg(test)]` far above the
        // module, and splitting on the bare attribute silently truncates
        // "production" to the text before the first helper — making these
        // guards pass or fail on the wrong slice of the file.
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("production source");
        assert!(production.contains("AND ($7::text IS NULL OR status = $7)"));
        assert!(production.contains("agent run status changed"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn generic_patch_cannot_mutate_a_task_bound_run_lifecycle(pool: sqlx::PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('generic-run-terminal','Generic run terminal') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'task','open',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,status,external_system) VALUES($1,$2,'running','hsm') RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-generic-run-terminal"),
            Some(pool.clone()),
        );
        let (refused_headers, refused_admission) =
            seed_admission(&pool, company_id, "run-probe").await;
        let refused = patch_agent_run(
            State(state),
            Path((company_id, run_id)),
            refused_headers,
            Extension(refused_admission),
            Json(PatchRunBody {
                status: Some("success".into()),
                expected_status: Some("running".into()),
                summary: Some("must not become authoritative".into()),
                meta: Some(json!({
                    "task_lifecycle_authority":"none",
                    "result_classification":"observational_nonterminal",
                })),
                finished_at: Some(true),
                failure: None,
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(refused.0, StatusCode::CONFLICT);
        assert_eq!(
            refused.1 .0["code"],
            "task_bound_run_lifecycle_writer_forbidden"
        );
        let state: (String, Option<String>, SqlxJson<Value>) =
            sqlx::query_as("SELECT status,finished_at::text,meta FROM agent_runs WHERE id=$1")
                .bind(run_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(state.0, "running");
        assert_eq!(state.1, None);
        assert!(state.2 .0.get("task_lifecycle_authority").is_none());
        assert!(state.2 .0.get("result_classification").is_none());

        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-generic-run-content"),
            Some(pool.clone()),
        );
        let (content_refused_headers, content_refused_admission) =
            seed_admission(&pool, company_id, "run-probe").await;
        let content_refused = patch_agent_run(
            State(state),
            Path((company_id, run_id)),
            content_refused_headers,
            Extension(content_refused_admission),
            Json(PatchRunBody {
                status: None,
                expected_status: None,
                summary: Some("generic writer content".into()),
                meta: Some(json!({"caller_result":"must not persist"})),
                finished_at: None,
                failure: None,
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(content_refused.0, StatusCode::CONFLICT);
        assert_eq!(
            content_refused.1 .0["code"],
            "task_bound_run_lifecycle_writer_forbidden"
        );
        let unchanged: (Option<String>, SqlxJson<Value>) =
            sqlx::query_as("SELECT summary,meta FROM agent_runs WHERE id=$1")
                .bind(run_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(unchanged.0, None);
        assert!(unchanged.1 .0.get("caller_result").is_none());

        sqlx::query("UPDATE agent_runs SET status='success',finished_at=now() WHERE id=$1")
            .bind(run_id)
            .execute(&pool)
            .await
            .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-generic-run-terminal-rewind"),
            Some(pool.clone()),
        );
        let (rewind_headers, rewind_admission) =
            seed_admission(&pool, company_id, "run-probe").await;
        let rewind = patch_agent_run(
            State(state),
            Path((company_id, run_id)),
            rewind_headers,
            Extension(rewind_admission),
            Json(PatchRunBody {
                status: Some("running".into()),
                expected_status: Some("success".into()),
                summary: None,
                meta: None,
                finished_at: None,
                failure: None,
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(rewind.0, StatusCode::CONFLICT);
        assert_eq!(
            rewind.1 .0["code"],
            "task_bound_run_lifecycle_writer_forbidden"
        );
        assert_eq!(rewind.1 .0["current_status"], "success");
        let terminal_state: (String, Option<String>) =
            sqlx::query_as("SELECT status,finished_at::text FROM agent_runs WHERE id=$1")
                .bind(run_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(terminal_state.0, "success");
        assert!(terminal_state.1.is_some());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn created_observational_task_run_can_finalize_once_without_lifecycle_authority(
        pool: sqlx::PgPool,
    ) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('observational-run-finalize','Observational run finalize') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'task','open',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-observational-run-finalize"),
            Some(pool.clone()),
        );
        let (created_headers, created_admission) =
            seed_admission(&pool, company_id, "run-probe").await;
        let created = post_agent_run(
            State(state.clone()),
            Path(company_id),
            created_headers,
            Extension(created_admission),
            Json(CreateRunBody {
                task_id: Some(task_id),
                company_agent_id: None,
                external_run_id: Some("console-observational-run".into()),
                external_system: Some("operator-chat".into()),
                summary: Some("observing only".into()),
                meta: Some(json!({
                    "task_lifecycle_authority":"canonical",
                    "result_classification":"authoritative",
                    "caller_note":"preserved",
                })),
            }),
        )
        .await
        .unwrap();
        assert_eq!(created.0, StatusCode::CREATED);
        let run_id: Uuid = serde_json::from_value(created.1 .0["run"]["id"].clone()).unwrap();
        assert_eq!(
            created.1 .0["run"]["meta"]["task_lifecycle_authority"],
            "none"
        );
        assert_eq!(
            created.1 .0["run"]["meta"]["result_classification"],
            "observational_nonterminal"
        );
        assert_eq!(created.1 .0["run"]["meta"]["caller_note"], "preserved");

        let (finalized_headers, finalized_admission) =
            seed_admission(&pool, company_id, "run-probe").await;
        let finalized = patch_agent_run(
            State(state.clone()),
            Path((company_id, run_id)),
            finalized_headers,
            Extension(finalized_admission),
            Json(PatchRunBody {
                status: Some("success".into()),
                expected_status: Some("running".into()),
                summary: Some("observational result".into()),
                meta: Some(json!({
                    "task_lifecycle_authority":"canonical",
                    "result_classification":"authoritative",
                    "caller_result":"kept",
                })),
                finished_at: Some(true),
                failure: None,
            }),
        )
        .await
        .unwrap();
        assert_eq!(finalized.0["run"]["status"], "success");
        assert_eq!(finalized.0["run"]["summary"], "observational result");
        assert_eq!(
            finalized.0["run"]["meta"]["task_lifecycle_authority"],
            "none"
        );
        assert_eq!(
            finalized.0["run"]["meta"]["result_classification"],
            "observational_nonterminal"
        );
        assert_eq!(finalized.0["run"]["meta"]["caller_note"], "preserved");
        assert_eq!(finalized.0["run"]["meta"]["caller_result"], "kept");

        let row: (String, Option<String>, SqlxJson<Value>) =
            sqlx::query_as("SELECT status,finished_at::text,meta FROM agent_runs WHERE id=$1")
                .bind(run_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(row.0, "success");
        assert!(row.1.is_some());
        assert_eq!(row.2 .0["task_lifecycle_authority"], "none");
        assert_eq!(
            row.2 .0["result_classification"],
            "observational_nonterminal"
        );
        assert_eq!(row.2 .0["caller_note"], "preserved");
        assert_eq!(row.2 .0["caller_result"], "kept");

        let public = get_agent_run(State(state.clone()), Path((company_id, run_id)))
            .await
            .unwrap();
        assert_eq!(public.0["run"]["status"], "success");
        assert_eq!(public.0["run"]["summary"], "observational result");
        assert_eq!(public.0["run"]["meta"]["caller_note"], "preserved");
        assert_eq!(public.0["run"]["meta"]["caller_result"], "kept");

        let (replay_headers, replay_admission) =
            seed_admission(&pool, company_id, "run-probe").await;
        let replay = patch_agent_run(
            State(state),
            Path((company_id, run_id)),
            replay_headers,
            Extension(replay_admission),
            Json(PatchRunBody {
                status: Some("success".into()),
                expected_status: Some("running".into()),
                summary: None,
                meta: None,
                finished_at: Some(true),
                failure: None,
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(replay.0, StatusCode::CONFLICT);
        assert_eq!(
            replay.1 .0["code"],
            "observational_run_terminal_transition_invalid"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governed_idempotent_retry_renews_only_a_live_runs_exact_grant(pool: sqlx::PgPool) {
        let _env = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
        let previous_bearer = std::env::var("HSM_RUN_CAPABILITY_SIGNING_KEY").ok();
        std::env::set_var(
            "HSM_RUN_CAPABILITY_SIGNING_KEY",
            "base64:MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY=",
        );

        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('grant-renewal','Grant renewal') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-grant-renewal"),
            Some(pool.clone()),
        );
        let binding = HostModelBinding::host_selected(
            super::super::host_model_binding::SOURCE_ZERON_SELECTED,
            "omp",
            "openrouter/stealth/ox-alpha",
            "zeron-desktop:test-grant-renewal",
        )
        .unwrap();
        let create_body = CreateRunBody {
            task_id: None,
            company_agent_id: None,
            external_run_id: Some("grant-renewal-run".into()),
            external_system: Some("zeron-desktop".into()),
            summary: None,
            meta: Some(json!({
                "execution_mode": "worker",
                "provider": "omp",
                "model": "openrouter/stealth/ox-alpha",
                "requested_workspace_roots": ["/workspace/project"],
                HOST_MODEL_BINDING_META_KEY: binding,
            })),
        };

        let (create_headers, create_admission) =
            seed_admission(&pool, company_id, "grant-owner").await;
        let created = post_agent_run(
            State(state.clone()),
            Path(company_id),
            create_headers,
            Extension(create_admission),
            Json(create_body),
        )
        .await
        .unwrap();
        assert_eq!(created.0, StatusCode::CREATED);
        let run_id = created.1 .0["run"]["id"].as_str().unwrap().to_owned();
        let first_grant = created.1 .0["run_capability_grant"].clone();

        let (retry_headers, retry_admission) =
            seed_admission(&pool, company_id, "grant-owner").await;
        let retried = post_agent_run(
            State(state.clone()),
            Path(company_id),
            retry_headers,
            Extension(retry_admission),
            Json(CreateRunBody {
                task_id: None,
                company_agent_id: None,
                external_run_id: Some("grant-renewal-run".into()),
                external_system: Some("zeron-desktop".into()),
                summary: None,
                meta: None,
            }),
        )
        .await
        .unwrap();
        assert_eq!(retried.0, StatusCode::OK);
        assert_eq!(retried.1 .0["idempotent"], true);
        assert_eq!(retried.1 .0["run"]["id"], run_id);
        let second_grant = retried.1 .0["run_capability_grant"].clone();
        assert_ne!(
            first_grant["claims"]["grant_id"],
            second_grant["claims"]["grant_id"]
        );
        assert_ne!(first_grant["signature"], second_grant["signature"]);

        let event_counts: (i64, i64) = sqlx::query_as(
            r#"SELECT
                 count(*) FILTER (WHERE action='run_capability_grant_issued'),
                 count(*) FILTER (WHERE action='agent_run_created')
               FROM governance_events
               WHERE company_id=$1 AND subject_type='agent_run' AND subject_id=$2"#,
        )
        .bind(company_id)
        .bind(&run_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(event_counts, (2, 1));

        sqlx::query("UPDATE agent_runs SET status='success',finished_at=now() WHERE id=$1")
            .bind(Uuid::parse_str(&run_id).unwrap())
            .execute(&pool)
            .await
            .unwrap();
        let (terminal_headers, terminal_admission) =
            seed_admission(&pool, company_id, "grant-owner").await;
        let terminal_retry = post_agent_run(
            State(state),
            Path(company_id),
            terminal_headers,
            Extension(terminal_admission),
            Json(CreateRunBody {
                task_id: None,
                company_agent_id: None,
                external_run_id: Some("grant-renewal-run".into()),
                external_system: Some("zeron-desktop".into()),
                summary: None,
                meta: None,
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(terminal_retry.0, StatusCode::CONFLICT);
        assert_eq!(terminal_retry.1 .0["error"], "run_capability_run_inactive");

        match previous_bearer {
            Some(value) => std::env::set_var("HSM_RUN_CAPABILITY_SIGNING_KEY", value),
            None => std::env::remove_var("HSM_RUN_CAPABILITY_SIGNING_KEY"),
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn active_runtime_policy_selects_a_non_delegable_subagent_run_grant(pool: sqlx::PgPool) {
        let _env = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
        let previous_bearer = std::env::var("HSM_RUN_CAPABILITY_SIGNING_KEY").ok();
        std::env::set_var(
            "HSM_RUN_CAPABILITY_SIGNING_KEY",
            "base64:MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY=",
        );
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('subagent-grant-policy','Subagent grant policy') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO runtime_policy_versions
               (company_id,version,title,policy,evidence,activated_by,is_active)
               VALUES($1,'gestion-velora-subagents-v1','Governed subagents',$2,'{}','owner',true)"#,
        )
        .bind(company_id)
        .bind(SqlxJson(json!({
            "run_capabilities": {
                "subagents": {
                    "enabled": true,
                    "approval": "required",
                    "max_depth": 2,
                    "max_tree_spawns": 4,
                    "budget_monthly_cents": 2500,
                    "allowed_roles": ["scout", "reviewer", "worker"]
                }
            }
        })))
        .execute(&pool)
        .await
        .unwrap();
        let binding = HostModelBinding::host_selected(
            super::super::host_model_binding::SOURCE_ZERON_SELECTED,
            "omp",
            "openrouter/stealth/ox-alpha",
            "zeron-desktop:test-subagent-policy",
        )
        .unwrap();
        let (headers, admission) = seed_admission(&pool, company_id, "grant-owner").await;
        let created = post_agent_run(
            State(ConsoleState::new(
                std::path::PathBuf::from("/tmp/hsm-subagent-grant-policy"),
                Some(pool.clone()),
            )),
            Path(company_id),
            headers,
            Extension(admission),
            Json(CreateRunBody {
                task_id: None,
                company_agent_id: None,
                external_run_id: Some("subagent-policy-run".into()),
                external_system: Some("zeron-desktop".into()),
                summary: None,
                meta: Some(json!({
                    "execution_mode": "worker",
                    "provider": "omp",
                    "model": "openrouter/stealth/ox-alpha",
                    "requested_workspace_roots": ["/workspace/project"],
                    "request_allow_subagents": true,
                    HOST_MODEL_BINDING_META_KEY: binding,
                })),
            }),
        )
        .await
        .unwrap();

        let run = &created.1 .0["run"];
        let claims = &created.1 .0["run_capability_grant"]["claims"];
        assert_eq!(run["meta"]["allow_subagents"], true);
        assert!(run["meta"].get("request_allow_subagents").is_none());
        assert_eq!(run["meta"]["policy_version"], "gestion-velora-subagents-v1");
        assert!(run["task_id"].as_str().is_some());
        assert_eq!(run["meta"]["auto_parent_task_id"], run["task_id"]);
        let parent_task_state: String =
            sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1 AND company_id=$2")
                .bind(Uuid::parse_str(run["task_id"].as_str().unwrap()).unwrap())
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(parent_task_state, "in_progress");
        assert_eq!(claims["allow_subagents"], true);
        assert_eq!(claims["budget_monthly_cents"], 2500);
        assert_eq!(
            claims["guardrail_contract_digest"],
            run["meta"]["effective_guardrail_digest"]
        );
        assert_eq!(claims["delegable"], false);
        assert!(claims["mcp_tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool == "company_os_delegate_subagent"));
        let issuance: SqlxJson<Value> = sqlx::query_scalar(
            "SELECT payload FROM governance_events
              WHERE company_id=$1 AND action='run_capability_grant_issued'
                AND subject_type='agent_run' AND subject_id=$2
              ORDER BY created_at DESC,id DESC LIMIT 1",
        )
        .bind(company_id)
        .bind(run["id"].as_str().unwrap())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            issuance.0["guardrail_contract_digest"],
            run["meta"]["effective_guardrail_digest"]
        );
        let sealed: (String, String, SqlxJson<Value>) = sqlx::query_as(
            "SELECT schema,digest,document FROM agent_run_guardrail_contracts WHERE company_id=$1 AND run_id=$2",
        )
        .bind(company_id)
        .bind(Uuid::parse_str(run["id"].as_str().unwrap()).unwrap())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(sealed.0, "hsm.company_os.effective_guardrails.v1");
        assert_eq!(sealed.1, run["meta"]["effective_guardrail_digest"]);
        assert_eq!(sealed.2 .0["digest"], sealed.1);
        assert_eq!(sealed.2 .0["limits"]["requests"], 32);

        match previous_bearer {
            Some(value) => std::env::set_var("HSM_RUN_CAPABILITY_SIGNING_KEY", value),
            None => std::env::remove_var("HSM_RUN_CAPABILITY_SIGNING_KEY"),
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn desktop_orphan_reconciliation_uses_the_latest_grant_and_is_idempotent(
        pool: sqlx::PgPool,
    ) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('desktop-orphans','Desktop orphans') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let expired_run: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,external_run_id,external_system,status,meta) VALUES($1,'expired-desktop','zeron-desktop','running','{\"execution_mode\":\"worker\"}') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let renewed_run: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,external_run_id,external_system,status,meta) VALUES($1,'renewed-desktop','zeron-desktop','running','{\"execution_mode\":\"worker\"}') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let missing_grant_run: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,external_run_id,external_system,status,started_at,meta) VALUES($1,'missing-grant-desktop','zeron-desktop','running',now()-interval '2 hours','{\"execution_mode\":\"worker\"}') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        for (run_id, grant_id, expires_at_unix) in [
            (expired_run, Uuid::new_v4(), 1_i64),
            (renewed_run, Uuid::new_v4(), 1_i64),
            (renewed_run, Uuid::new_v4(), 4_102_444_800_i64),
        ] {
            sqlx::query(
                r#"INSERT INTO governance_events
                   (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
                   VALUES($1,'test','run_capability_grant_issued','agent_run',$2,$3,'info','system')"#,
            )
            .bind(company_id)
            .bind(run_id.to_string())
            .bind(SqlxJson(json!({
                "grant_id": grant_id,
                "expires_at_unix": expires_at_unix,
            })))
            .execute(&pool)
            .await
            .unwrap();
        }

        assert_eq!(
            reconcile_expired_host_runs(&pool, 30 * 60, 20)
                .await
                .unwrap(),
            2
        );
        assert_eq!(
            reconcile_expired_host_runs(&pool, 30 * 60, 20)
                .await
                .unwrap(),
            0
        );
        let statuses: Vec<(Uuid, String)> = sqlx::query_as(
            "SELECT id,status FROM agent_runs WHERE id=ANY($1) ORDER BY external_run_id",
        )
        .bind(vec![expired_run, missing_grant_run, renewed_run])
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            statuses,
            vec![
                (expired_run, "cancelled".into()),
                (missing_grant_run, "cancelled".into()),
                (renewed_run, "running".into()),
            ]
        );
        let event_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM run_execution_events WHERE run_id=$1 AND event_type='desktop_run_reconciled'",
        )
        .bind(expired_run)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(event_count, 1);
        let missing_grant_event: Option<String> = sqlx::query_scalar(
            "SELECT error_code FROM run_execution_events WHERE run_id=$1 AND event_type='desktop_run_reconciled'",
        )
        .bind(missing_grant_run)
        .fetch_optional(&pool)
        .await
        .unwrap();
        assert_eq!(
            missing_grant_event.as_deref(),
            Some("desktop_run_capability_grant_missing")
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn terminal_orphans_settle_on_grant_expiry_not_the_leaseless_window(pool: sqlx::PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('terminal-orphans','Terminal orphans') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let insert_run = |external_run_id: &'static str, started: &'static str| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, Uuid>(&format!(
                    "INSERT INTO agent_runs(company_id,external_run_id,external_system,status,started_at,meta) VALUES($1,$2,'companyos-terminal','running',{started},'{{\"execution_mode\":\"worker\"}}') RETURNING id"
                ))
                .bind(company_id)
                .bind(external_run_id)
                .fetch_one(&pool)
                .await
                .unwrap()
            }
        };
        let expired_run = insert_run("companyos-terminal:expired", "now()").await;
        // A live session started long ago keeps its run while its grant is
        // current, even past the 1-hour leaseless window.
        let live_run = insert_run("companyos-terminal:live", "now()-interval '2 days'").await;
        let missing_grant_run =
            insert_run("companyos-terminal:missing", "now()-interval '2 hours'").await;
        for (run_id, expires_at_unix) in [(expired_run, 1_i64), (live_run, 4_102_444_800_i64)] {
            sqlx::query(
                r#"INSERT INTO governance_events
                   (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
                   VALUES($1,'test','run_capability_grant_issued','agent_run',$2,$3,'info','system')"#,
            )
            .bind(company_id)
            .bind(run_id.to_string())
            .bind(SqlxJson(json!({
                "grant_id": Uuid::new_v4(),
                "expires_at_unix": expires_at_unix,
            })))
            .execute(&pool)
            .await
            .unwrap();
        }

        assert_eq!(
            reconcile_leaseless_running_runs(&pool, 3_600, 20)
                .await
                .unwrap(),
            0,
            "terminal runs settle by grant expiry, never by the leaseless window"
        );
        assert_eq!(
            reconcile_expired_host_runs(&pool, 30 * 60, 20)
                .await
                .unwrap(),
            2
        );
        assert_eq!(
            reconcile_expired_host_runs(&pool, 30 * 60, 20)
                .await
                .unwrap(),
            0,
            "reconciliation is idempotent"
        );
        let statuses: Vec<(Uuid, String)> = sqlx::query_as(
            "SELECT id,status FROM agent_runs WHERE id=ANY($1) ORDER BY external_run_id",
        )
        .bind(vec![expired_run, live_run, missing_grant_run])
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            statuses,
            vec![
                (expired_run, "cancelled".into()),
                (live_run, "running".into()),
                (missing_grant_run, "cancelled".into()),
            ]
        );
        let events: Vec<(Uuid, Option<String>)> = sqlx::query_as(
            "SELECT run_id,error_code FROM run_execution_events WHERE run_id=ANY($1) AND event_type='terminal_run_reconciled' ORDER BY run_id",
        )
        .bind(vec![expired_run, missing_grant_run])
        .fetch_all(&pool)
        .await
        .unwrap();
        let mut expected = vec![
            (expired_run, Some("terminal_settlement_missing".to_string())),
            (
                missing_grant_run,
                Some("terminal_run_capability_grant_missing".to_string()),
            ),
        ];
        expected.sort();
        assert_eq!(events, expected);
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND actor='terminal_run_reconciler' AND action='terminal_run_reconciled'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(receipts, 2, "one governance receipt per reconciled run");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn agent_run_list_paginates_in_stable_order(pool: sqlx::PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('agent-run-pagination','Agent run pagination') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        for (external_run_id, started_at) in [
            ("run-old", "2026-07-30T00:00:00Z"),
            ("run-middle", "2026-07-30T01:00:00Z"),
            ("run-new", "2026-07-30T02:00:00Z"),
        ] {
            sqlx::query(
                "INSERT INTO agent_runs(company_id,external_run_id,status,started_at) VALUES($1,$2,'running',$3::timestamptz)",
            )
            .bind(company_id)
            .bind(external_run_id)
            .bind(started_at)
            .execute(&pool)
            .await
            .unwrap();
        }
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-agent-run-pagination"),
            Some(pool),
        );
        let list = |offset| {
            list_agent_runs(
                State(state.clone()),
                Path(company_id),
                Query(ListRunsQuery {
                    task_id: None,
                    company_agent_id: None,
                    limit: Some(1),
                    offset: Some(offset),
                    status: None,
                    needs_human: None,
                    execution_mode: None,
                    operator_inbox: None,
                }),
            )
        };
        let first = list(0).await.expect("first page");
        let second = list(1).await.expect("second page");
        assert_eq!(first.0["runs"][0]["external_run_id"], "run-new");
        assert_eq!(second.0["runs"][0]["external_run_id"], "run-middle");
        assert_eq!(second.0["limit"], 1);
        assert_eq!(second.0["offset"], 1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn settlement_pending_is_masked_on_every_public_agent_run_response(pool: sqlx::PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('pending-public-projection','Pending public projection') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'pending task','open',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let run_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO agent_runs(
                   company_id,task_id,external_run_id,external_system,status,summary,meta
               ) VALUES(
                   $1,$2,'pending-public-external','hsm','settlement_pending',
                   'withheld completion result',
                   jsonb_build_object(
                       'execution_mode','worker',
                       'task_lifecycle_authority','canonical',
                       'result_classification','authoritative',
                       'dispatch_generation','pending-generation',
                       'execution_backend','native_hermes',
                       'pending_completion_note','withheld completion result',
                       'caller_secret','never public'
                   )
               ) RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-pending-public-projection"),
            Some(pool.clone()),
        );

        let get = get_agent_run(State(state.clone()), Path((company_id, run_id)))
            .await
            .unwrap();
        assert_pending_run_is_masked(&get.0["run"]);

        let list = list_agent_runs(
            State(state.clone()),
            Path(company_id),
            Query(ListRunsQuery {
                task_id: Some(task_id),
                company_agent_id: None,
                limit: Some(10),
                offset: None,
                status: Some("settlement_pending".into()),
                needs_human: None,
                execution_mode: None,
                operator_inbox: None,
            }),
        )
        .await
        .unwrap();
        let listed = list.0["runs"]
            .as_array()
            .and_then(|runs| runs.iter().find(|run| run["id"] == json!(run_id)))
            .expect("pending run is listed");
        assert_pending_run_is_masked(listed);

        let (patch_refused_headers, patch_refused_admission) =
            seed_admission(&pool, company_id, "run-probe").await;
        let patch_refused = patch_agent_run(
            State(state.clone()),
            Path((company_id, run_id)),
            patch_refused_headers,
            Extension(patch_refused_admission),
            Json(PatchRunBody {
                status: None,
                expected_status: None,
                summary: Some("replacement withheld result".into()),
                meta: Some(json!({
                    "task_lifecycle_authority":"none",
                    "result_classification":"observational_nonterminal",
                    "pending_completion_note":"replacement withheld result",
                    "caller_secret":"still never public",
                })),
                finished_at: None,
                failure: None,
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(patch_refused.0, StatusCode::CONFLICT);
        assert_eq!(
            patch_refused.1 .0["code"],
            "task_bound_run_lifecycle_writer_forbidden"
        );

        let (idempotent_headers, idempotent_admission) =
            seed_admission(&pool, company_id, "run-probe").await;
        let idempotent = post_agent_run(
            State(state),
            Path(company_id),
            idempotent_headers,
            Extension(idempotent_admission),
            Json(CreateRunBody {
                task_id: Some(task_id),
                company_agent_id: None,
                external_run_id: Some("pending-public-external".into()),
                external_system: Some("hsm".into()),
                summary: Some("caller should not replace pending result".into()),
                meta: Some(json!({
                    "task_lifecycle_authority":"none",
                    "result_classification":"observational_nonterminal",
                })),
            }),
        )
        .await
        .unwrap();
        assert_eq!(idempotent.0, StatusCode::OK);
        assert_eq!(idempotent.1 .0["idempotent"], true);
        assert_pending_run_is_masked(&idempotent.1 .0["run"]);

        let stored: (Option<String>, SqlxJson<Value>) =
            sqlx::query_as("SELECT summary,meta FROM agent_runs WHERE id=$1")
                .bind(run_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(stored.0.as_deref(), Some("withheld completion result"));
        assert_eq!(stored.1 .0["task_lifecycle_authority"], "canonical");
        assert_eq!(stored.1 .0["result_classification"], "authoritative");
        assert!(stored.1 .0.get("caller_secret").is_some());
        assert!(stored.1 .0.get("pending_completion_note").is_some());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn agent_run_reads_expose_lease_recovery_and_enforce_tenant_scope(pool: sqlx::PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('agent-run-proof','Agent run proof') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let other_company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('agent-run-proof-other','Other') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Lease proof',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let generation = Uuid::new_v4();
        let run_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO agent_runs(
                   company_id,task_id,external_run_id,external_system,status,native_session_id,
                   worker_lease_generation,worker_lease_heartbeat_at,worker_lease_expires_at
               ) VALUES($1,$2,'lease-proof','hsm','running','native-session-proof',$3,
                        now(),now()+interval '5 minutes')
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id)
        .bind(generation)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO task_events(
                   task_id,company_id,event_type,actor,payload,seq
               ) VALUES($2,$1,'execution_recovered','native-worker-reconciler',
                        jsonb_build_object('run_id',$3::text),1)"#,
        )
        .bind(company_id)
        .bind(task_id)
        .bind(run_id)
        .execute(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-agent-run-proof"),
            Some(pool),
        );

        let list = list_agent_runs(
            State(state.clone()),
            Path(company_id),
            Query(ListRunsQuery {
                task_id: Some(task_id),
                company_agent_id: None,
                limit: Some(10),
                offset: Some(0),
                status: None,
                needs_human: None,
                execution_mode: None,
                operator_inbox: None,
            }),
        )
        .await
        .expect("tenant run list")
        .0;
        assert_eq!(
            list["runs"][0]["lease"]["native_session_id"],
            "native-session-proof"
        );
        assert_eq!(
            list["runs"][0]["lease"]["worker_lease_generation"],
            generation.to_string()
        );
        assert_eq!(list["runs"][0]["lease"]["recovery_count"], 1);
        assert!(list["runs"][0]["lease"]["worker_lease_heartbeat_at"].is_string());
        assert!(list["runs"][0]["lease"]["worker_lease_expires_at"].is_string());

        let detail = get_agent_run(State(state.clone()), Path((company_id, run_id)))
            .await
            .expect("tenant run detail")
            .0;
        assert_eq!(detail["run"]["id"], run_id.to_string());
        assert_eq!(detail["run"]["lease"]["recovery_count"], 1);

        let foreign = get_agent_run(State(state), Path((other_company_id, run_id)))
            .await
            .expect_err("another tenant must not read the run");
        assert_eq!(foreign.0, StatusCode::NOT_FOUND);
    }

    fn assert_pending_run_is_masked(run: &Value) {
        assert_eq!(run["status"], "settlement_pending");
        assert_eq!(run["summary"], Value::Null);
        assert_eq!(run["finished_at"], Value::Null);
        assert_eq!(run["meta"]["execution_mode"], "worker");
        assert_eq!(run["meta"]["task_lifecycle_authority"], "canonical");
        assert_eq!(run["meta"]["dispatch_generation"], "pending-generation");
        assert_eq!(run["meta"]["execution_backend"], "hsm_native_worker");
        assert_eq!(run["meta"]["external_close_required"], true);
        assert_eq!(run["meta"]["result_withheld_until_settlement"], true);
        assert!(run["meta"].get("result_classification").is_none());
        assert!(run["meta"].get("pending_completion_note").is_none());
        assert!(run["meta"].get("caller_secret").is_none());
    }
}
