//! Monotonic per-`run_id` execution trace for agent-chat / harness (TurnPlan v1 grammar).

use axum::{
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::no_db;

const RUN_EVENTS_SETTLEMENT_PENDING_CODE: &str = "run_events_settlement_pending";

pub const COMPANY_ACTION_EVENT_SCHEMA_V1: &str = "hsm.company_os.action_event.v1";

#[derive(Debug, Deserialize)]
pub struct RunEventsQuery {
    #[serde(default)]
    pub after_seq: Option<i64>,
    #[serde(default = "default_limit")]
    pub limit: i64,
}

fn default_limit() -> i64 {
    500
}

#[derive(Debug, Deserialize)]
pub struct AppendRunEventBody {
    pub event_type: String,
    #[serde(default)]
    pub phase: Option<String>,
    #[serde(default)]
    pub lane: Option<String>,
    #[serde(default)]
    pub backend: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub tool_name: Option<String>,
    #[serde(default)]
    pub duration_ms: Option<i32>,
    #[serde(default)]
    pub error_code: Option<String>,
    #[serde(default)]
    pub fallback_reason: Option<String>,
    #[serde(default)]
    pub payload: Option<Value>,
}

#[derive(sqlx::FromRow)]
struct RunTaskBinding {
    task_id: Option<Uuid>,
    status: String,
}

#[derive(sqlx::FromRow)]
struct ListedRunExecutionEventRow {
    run_status: String,
    id: Option<Uuid>,
    event_seq: Option<i64>,
    event_type: Option<String>,
    phase: Option<String>,
    ts: Option<chrono::DateTime<chrono::Utc>>,
    lane: Option<String>,
    backend: Option<String>,
    model: Option<String>,
    tool_name: Option<String>,
    duration_ms: Option<i32>,
    error_code: Option<String>,
    fallback_reason: Option<String>,
    payload: Option<SqlxJson<Value>>,
}

impl ListedRunExecutionEventRow {
    fn into_event(self, run_id: Uuid) -> Result<Option<RunExecutionEventRow>, sqlx::Error> {
        let Some(id) = self.id else {
            return Ok(None);
        };
        let missing = || sqlx::Error::Protocol("joined execution event is incomplete".into());
        Ok(Some(RunExecutionEventRow {
            id,
            run_id,
            event_seq: self.event_seq.ok_or_else(missing)?,
            event_type: self.event_type.ok_or_else(missing)?,
            phase: self.phase,
            ts: self.ts.ok_or_else(missing)?,
            lane: self.lane,
            backend: self.backend,
            model: self.model,
            tool_name: self.tool_name,
            duration_ms: self.duration_ms,
            error_code: self.error_code,
            fallback_reason: self.fallback_reason,
            payload: self.payload.ok_or_else(missing)?,
        }))
    }
}

#[derive(sqlx::FromRow, Serialize)]
pub struct RunExecutionEventRow {
    pub id: Uuid,
    pub run_id: Uuid,
    pub event_seq: i64,
    pub event_type: String,
    pub phase: Option<String>,
    pub ts: chrono::DateTime<chrono::Utc>,
    pub lane: Option<String>,
    pub backend: Option<String>,
    pub model: Option<String>,
    pub tool_name: Option<String>,
    pub duration_ms: Option<i32>,
    pub error_code: Option<String>,
    pub fallback_reason: Option<String>,
    pub payload: SqlxJson<Value>,
}

pub async fn next_run_seq_tx(
    tx: &mut Transaction<'_, Postgres>,
    run_id: Uuid,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        r#"UPDATE agent_runs
           SET next_event_seq = next_event_seq + 1
           WHERE id = $1
           RETURNING next_event_seq"#,
    )
    .bind(run_id)
    .fetch_one(&mut **tx)
    .await
}

async fn next_run_seq_for_parent_tx(
    tx: &mut Transaction<'_, Postgres>,
    run_id: Uuid,
    company_id: Uuid,
    task_id: Option<Uuid>,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        r#"UPDATE agent_runs
           SET next_event_seq = next_event_seq + 1
           WHERE id = $1
             AND company_id = $2
             AND task_id IS NOT DISTINCT FROM $3
           RETURNING next_event_seq"#,
    )
    .bind(run_id)
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&mut **tx)
    .await
}

/// Transaction-bound append INCLUDING the settlement guard: it takes the task row `FOR UPDATE`
/// and refuses a run in `settlement_pending`. Callers must use this rather than `append_tx`,
/// which performs the insert only — bypassing it lets an event land after settlement.
pub async fn append_guarded_tx(
    tx: &mut Transaction<'_, Postgres>,
    run_id: Uuid,
    company_id: Uuid,
    task_id: Option<Uuid>,
    body: &AppendRunEventBody,
) -> Result<RunExecutionEventRow, sqlx::Error> {
    if let Some(task_id) = task_id {
        let locked_task: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM tasks WHERE id=$1 AND company_id=$2 FOR UPDATE")
                .bind(task_id)
                .bind(company_id)
                .fetch_optional(&mut **tx)
                .await?;
        if locked_task != Some(task_id) {
            return Err(sqlx::Error::RowNotFound);
        }
    }
    let status: Option<String> = sqlx::query_scalar(
        r#"SELECT status FROM agent_runs
           WHERE id=$1 AND company_id=$2 AND task_id IS NOT DISTINCT FROM $3
           FOR UPDATE"#,
    )
    .bind(run_id)
    .bind(company_id)
    .bind(task_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(status) = status else {
        return Err(sqlx::Error::RowNotFound);
    };
    if status == "settlement_pending" {
        return Err(sqlx::Error::Protocol(
            RUN_EVENTS_SETTLEMENT_PENDING_CODE.into(),
        ));
    }
    let row = append_tx(&mut *tx, run_id, company_id, task_id, body).await?;
    Ok(row)
}

pub async fn append(
    pool: &PgPool,
    run_id: Uuid,
    company_id: Uuid,
    task_id: Option<Uuid>,
    body: &AppendRunEventBody,
) -> Result<RunExecutionEventRow, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let row = append_guarded_tx(&mut tx, run_id, company_id, task_id, body).await?;
    tx.commit().await?;
    Ok(row)
}

pub async fn append_tx(
    tx: &mut Transaction<'_, Postgres>,
    run_id: Uuid,
    company_id: Uuid,
    task_id: Option<Uuid>,
    body: &AppendRunEventBody,
) -> Result<RunExecutionEventRow, sqlx::Error> {
    let seq = next_run_seq_for_parent_tx(tx, run_id, company_id, task_id).await?;
    let payload =
        normalize_payload_for_raw_output_contract(body.tool_name.as_deref(), body.payload.clone());
    let row = sqlx::query_as::<_, RunExecutionEventRow>(
        r#"INSERT INTO run_execution_events (
               run_id, company_id, task_id, event_seq, event_type, phase,
               lane, backend, model, tool_name, duration_ms, error_code, fallback_reason, payload
           ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)
           RETURNING id, run_id, event_seq, event_type, phase, ts, lane, backend, model,
                     tool_name, duration_ms, error_code, fallback_reason, payload"#,
    )
    .bind(run_id)
    .bind(company_id)
    .bind(task_id)
    .bind(seq)
    .bind(&body.event_type)
    .bind(body.phase.as_deref())
    .bind(body.lane.as_deref())
    .bind(body.backend.as_deref())
    .bind(body.model.as_deref())
    .bind(body.tool_name.as_deref())
    .bind(body.duration_ms)
    .bind(body.error_code.as_deref())
    .bind(body.fallback_reason.as_deref())
    .bind(SqlxJson(payload))
    .fetch_one(&mut **tx)
    .await?;
    Ok(row)
}

pub async fn record_reputation_after_commit(
    pool: &PgPool,
    run_id: Uuid,
    company_id: Uuid,
    task_id: Option<Uuid>,
    body: &AppendRunEventBody,
) {
    if let Some(event_kind) = reputation_event_kind(&body.event_type) {
        crate::company_os::reputation::record_reputation_event(
            Some(pool),
            Some(company_id),
            task_id,
            Some(run_id),
            body.lane.as_deref().or(body.backend.as_deref()),
            "run",
            &run_id.to_string(),
            event_kind,
            None,
            json!({
                "surface": "run_execution_events",
                "event_type": body.event_type,
                "phase": body.phase,
                "tool_name": body.tool_name,
                "error_code": body.error_code,
                "fallback_reason": body.fallback_reason,
            }),
        )
        .await;
    }
}

fn reputation_event_kind(event_type: &str) -> Option<&'static str> {
    let event = event_type.to_ascii_lowercase();
    if event.contains("rollback") {
        Some("rollback")
    } else if event.contains("correction") || event.contains("self_correct") {
        Some("correction")
    } else if event.contains("reject") || event.contains("denied") {
        Some("rejection")
    } else if event.contains("approval") || event.contains("approved") {
        Some("approval")
    } else if event.contains("success") || event.contains("succeeded") {
        Some("success")
    } else if event.contains("failure") || event.contains("failed") || event.contains("error") {
        Some("failure")
    } else {
        None
    }
}

fn string_field(payload: &Map<String, Value>, key: &str) -> Option<String> {
    payload
        .get(key)
        .and_then(|value| value.as_str())
        .filter(|value| !value.is_empty())
        .map(ToString::to_string)
}

fn join_raw_output(stdout: Option<String>, stderr: Option<String>) -> Option<String> {
    match (stdout, stderr) {
        (Some(out), Some(err)) => Some(format!("{out}{err}")),
        (Some(out), None) => Some(out),
        (None, Some(err)) => Some(err),
        (None, None) => None,
    }
}

fn normalize_payload_for_raw_output_contract(
    tool_name: Option<&str>,
    payload: Option<Value>,
) -> Value {
    let mut object = match payload.unwrap_or_else(|| json!({})) {
        Value::Object(map) => map,
        other => {
            let mut map = Map::new();
            map.insert("value".to_string(), other);
            map
        }
    };

    let raw_output = string_field(&object, "raw_output")
        .or_else(|| string_field(&object, "rawOutput"))
        .or_else(|| {
            join_raw_output(
                string_field(&object, "stdout"),
                string_field(&object, "stderr"),
            )
        });

    let raw_available = raw_output.is_some();
    if let Some(raw) = raw_output {
        object.insert("raw_output".to_string(), Value::String(raw));
    }

    object.insert(
        "raw_output_contract".to_string(),
        json!({
            "raw_available": raw_available,
            "display_preference": "compact_timeline",
            "raw_field": if raw_available { "raw_output" } else { "" },
            "tool_name": tool_name,
        }),
    );

    Value::Object(object)
}

pub async fn append_fire_and_forget(
    pool: &PgPool,
    run_id: Uuid,
    company_id: Uuid,
    task_id: Option<Uuid>,
    body: AppendRunEventBody,
) {
    let _ = append(pool, run_id, company_id, task_id, &body).await;
}

pub async fn list_after_seq(
    pool: &PgPool,
    run_id: Uuid,
    after_seq: i64,
    limit: i64,
) -> Result<Vec<RunExecutionEventRow>, sqlx::Error> {
    let limit = limit.clamp(1, 2000);
    sqlx::query_as::<_, RunExecutionEventRow>(
        r#"SELECT id, run_id, event_seq, event_type, phase, ts, lane, backend, model,
                  tool_name, duration_ms, error_code, fallback_reason, payload
           FROM run_execution_events
           WHERE run_id = $1 AND event_seq > $2
           ORDER BY event_seq ASC
           LIMIT $3"#,
    )
    .bind(run_id)
    .bind(after_seq)
    .bind(limit)
    .fetch_all(pool)
    .await
}

pub fn row_to_json(row: &RunExecutionEventRow) -> Value {
    json!({
        "schema": COMPANY_ACTION_EVENT_SCHEMA_V1,
        "grammar": "operator_stream_v1",
        "id": row.id,
        "run_id": row.run_id,
        "event_seq": row.event_seq,
        "event_type": row.event_type,
        "phase": row.phase,
        "ts": row.ts,
        "lane": row.lane,
        "backend": row.backend,
        "model": row.model,
        "tool_name": row.tool_name,
        "duration_ms": row.duration_ms,
        "error_code": row.error_code,
        "fallback_reason": row.fallback_reason,
        "payload": row.payload.0,
    })
}

fn row_to_pending_json(row: &RunExecutionEventRow) -> Value {
    let terminal = matches!(
        row.event_type.as_str(),
        "external_adapter_runner_completed" | "execution_complete" | "assistant_message"
    );
    json!({
        "schema": COMPANY_ACTION_EVENT_SCHEMA_V1,
        "grammar": "operator_stream_v1",
        "id": row.id,
        "run_id": row.run_id,
        "event_seq": row.event_seq,
        "event_type": if terminal { "execution_settlement_pending" } else { row.event_type.as_str() },
        "phase": if terminal { Value::String("settlement_pending".into()) } else { row.phase.clone().map(Value::String).unwrap_or(Value::Null) },
        "ts": row.ts,
        "lane": row.lane,
        "backend": row.backend,
        "payload": {
            "external_close_required": true,
            "result_withheld_until_settlement": true,
        },
    })
}

pub fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/agent-runs/:run_id/execution-events",
        axum::routing::get(list_run_events).post(append_run_event),
    )
}

async fn lookup_run_task_binding(
    pool: &PgPool,
    run_id: Uuid,
    company_id: Uuid,
) -> Result<Option<RunTaskBinding>, sqlx::Error> {
    sqlx::query_as::<_, RunTaskBinding>(
        "SELECT task_id,status FROM agent_runs WHERE id = $1 AND company_id = $2",
    )
    .bind(run_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await
}

async fn append_run_event(
    State(st): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<AppendRunEventBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let Some(binding) = lookup_run_task_binding(pool, run_id, company_id)
        .await
        .map_err(internal)?
    else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "run not found" })),
        ));
    };
    if binding.status == "settlement_pending" {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error":"execution events are immutable while external close is pending",
                "code":"run_events_settlement_pending",
            })),
        ));
    }
    if let Some(phase) = body.phase.as_deref() {
        super::vcs_rewind::checkpoint_run_phase_boundary(pool, company_id, run_id, phase)
            .await
            .map_err(|error| {
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    Json(json!({
                        "error": "phase-boundary VCS rewind checkpoint failed",
                        "detail": error,
                    })),
                )
            })?;
    }
    // The phase-boundary VCS checkpoint above dispatches to the broker; the transaction opens
    // only afterwards so no pool connection is held across that request.
    let mut tx = pool.begin().await.map_err(internal)?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let row = append_guarded_tx(&mut tx, run_id, company_id, binding.task_id, &body)
        .await
        .map_err(|error| {
            if matches!(&error, sqlx::Error::Protocol(message) if message == RUN_EVENTS_SETTLEMENT_PENDING_CODE)
            {
                (
                    StatusCode::CONFLICT,
                    Json(json!({
                        "error":"execution events are immutable while external close is pending",
                        "code":RUN_EVENTS_SETTLEMENT_PENDING_CODE,
                    })),
                )
            } else {
                internal(error)
            }
        })?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row_to_json(&row)))
}

async fn list_run_events(
    State(st): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    Query(q): Query<RunEventsQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let after = q.after_seq.unwrap_or(0);
    let limit = q.limit.clamp(1, 2000);
    // Status and events must share one MVCC snapshot. Reading status first and
    // events second can expose a terminal payload committed between statements
    // while applying the stale pre-settlement status.
    let joined = sqlx::query_as::<_, ListedRunExecutionEventRow>(
        r#"SELECT run.status AS run_status,
                  event.id, event.event_seq, event.event_type, event.phase, event.ts,
                  event.lane, event.backend, event.model, event.tool_name,
                  event.duration_ms, event.error_code, event.fallback_reason, event.payload
           FROM agent_runs run
           LEFT JOIN LATERAL (
               SELECT id, event_seq, event_type, phase, ts, lane, backend, model,
                      tool_name, duration_ms, error_code, fallback_reason, payload
               FROM run_execution_events
               WHERE run_id=run.id AND event_seq>$3
               ORDER BY event_seq ASC
               LIMIT $4
           ) event ON TRUE
           WHERE run.id=$1 AND run.company_id=$2
           ORDER BY event.event_seq ASC NULLS LAST"#,
    )
    .bind(run_id)
    .bind(company_id)
    .bind(after)
    .bind(limit)
    .fetch_all(pool)
    .await
    .map_err(internal)?;
    let Some(first) = joined.first() else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "run not found" })),
        ));
    };
    let run_status = first.run_status.clone();
    let rows = joined
        .into_iter()
        .map(|row| row.into_event(run_id))
        .collect::<Result<Vec<_>, _>>()
        .map_err(internal)?
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    let events: Vec<Value> = if run_status == "settlement_pending" {
        rows.iter().map(row_to_pending_json).collect()
    } else {
        rows.iter().map(row_to_json).collect()
    };
    let last_seq = rows.last().map(|r| r.event_seq);
    Ok(Json(json!({
        "run_id": run_id,
        "events": events,
        "last_seq": last_seq,
    })))
}

fn internal(e: sqlx::Error) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": e.to_string() })),
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    /// Seed an owner principal and the admission the middleware would have inserted, so a handler
    /// that now revalidates still reaches the behaviour these tests assert.
    async fn seed_event_admission(
        pool: &PgPool,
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
        let raw = format!("hsmp_rev_{name}_{company_id}");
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
        // tbh.1 fail-closed default: delegate the tasks scope so appends reach
        // the settlement lock they must queue behind.
        let grantor_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'delegation-root','owner','active') ON CONFLICT(company_id,name) DO UPDATE SET status='active' RETURNING id",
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
        .bind(crate::company_os::work_package_governance::SCOPE_TASKS)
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

    use super::*;
    use tokio::sync::Barrier;

    async fn seed_run(pool: &PgPool, slug: &str) -> (Uuid, Uuid, Uuid) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id",
        )
        .bind(slug)
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company");
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Run task',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("seed task");
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,status) VALUES($1,$2,'running') RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(pool)
        .await
        .expect("seed run");
        (company_id, task_id, run_id)
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn pending_run_events_withhold_payload_and_refuse_new_appends(pool: PgPool) {
        let (company_id, task_id, run_id) = seed_run(&pool, "pending-run-events").await;
        append(
            &pool,
            run_id,
            company_id,
            Some(task_id),
            &AppendRunEventBody {
                event_type: "external_adapter_runner_completed".into(),
                phase: Some("complete".into()),
                lane: Some("external".into()),
                backend: Some("external_adapter".into()),
                model: None,
                tool_name: None,
                duration_ms: None,
                error_code: None,
                fallback_reason: None,
                payload: Some(json!({"summary":"secret result","message":"secret"})),
            },
        )
        .await
        .unwrap();
        sqlx::query("UPDATE agent_runs SET status='settlement_pending' WHERE id=$1")
            .bind(run_id)
            .execute(&pool)
            .await
            .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-pending-run-events"),
            Some(pool.clone()),
        );

        let listed = list_run_events(
            State(state.clone()),
            Path((company_id, run_id)),
            Query(RunEventsQuery {
                after_seq: None,
                limit: 10,
            }),
        )
        .await
        .unwrap();
        let event = &listed.0["events"][0];
        assert_eq!(event["event_type"], "execution_settlement_pending");
        assert_eq!(event["phase"], "settlement_pending");
        assert_eq!(event["payload"]["result_withheld_until_settlement"], true);
        assert!(event["payload"].get("summary").is_none());
        assert!(event.get("model").is_none());
        assert!(event.get("tool_name").is_none());

        let (evt_headers, evt_admission) =
            seed_event_admission(&pool, company_id, "event-operator").await;
        let refused = append_run_event(
            State(state),
            Path((company_id, run_id)),
            evt_headers,
            Extension(evt_admission),
            Json(AppendRunEventBody {
                event_type: "assistant_message".into(),
                phase: Some("complete".into()),
                lane: None,
                backend: None,
                model: None,
                tool_name: None,
                duration_ms: None,
                error_code: None,
                fallback_reason: None,
                payload: Some(json!({"text":"forged result"})),
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(refused.0, StatusCode::CONFLICT);
        assert_eq!(refused.1 .0["code"], "run_events_settlement_pending");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn settlement_wins_over_a_concurrent_public_event_append(pool: PgPool) {
        let (company_id, task_id, run_id) = seed_run(&pool, "pending-run-event-race").await;
        let mut settlement = pool.begin().await.unwrap();
        sqlx::query("SELECT id FROM tasks WHERE id=$1 AND company_id=$2 FOR UPDATE")
            .bind(task_id)
            .bind(company_id)
            .execute(&mut *settlement)
            .await
            .unwrap();
        sqlx::query("UPDATE agent_runs SET status='settlement_pending' WHERE id=$1")
            .bind(run_id)
            .execute(&mut *settlement)
            .await
            .unwrap();

        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-pending-run-event-race"),
            Some(pool.clone()),
        );
        let seed_pool = pool.clone();
        let append = tokio::spawn(async move {
            let (evt_headers, evt_admission) =
                seed_event_admission(&seed_pool, company_id, "event-operator").await;
            append_run_event(
                State(state),
                Path((company_id, run_id)),
                evt_headers,
                Extension(evt_admission),
                Json(AppendRunEventBody {
                    event_type: "assistant_message".into(),
                    phase: Some("complete".into()),
                    lane: None,
                    backend: None,
                    model: None,
                    tool_name: None,
                    duration_ms: None,
                    error_code: None,
                    fallback_reason: None,
                    payload: Some(json!({"text":"forged after settlement"})),
                }),
            )
            .await
        });
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(
            !append.is_finished(),
            "event append must wait behind the task-first settlement lock"
        );
        settlement.commit().await.unwrap();

        let refused = append.await.unwrap().unwrap_err();
        assert_eq!(refused.0, StatusCode::CONFLICT);
        assert_eq!(refused.1 .0["code"], RUN_EVENTS_SETTLEMENT_PENDING_CODE);
        let (events, next_seq): (i64, i64) = sqlx::query_as(
            r#"SELECT (SELECT count(*) FROM run_execution_events WHERE run_id=$1),
                      (SELECT next_event_seq FROM agent_runs WHERE id=$1)"#,
        )
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!((events, next_seq), (0, 0));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn event_listing_uses_one_snapshot_across_terminal_settlement(pool: PgPool) {
        let (company_id, task_id, run_id) = seed_run(&pool, "pending-run-event-read-race").await;
        append(
            &pool,
            run_id,
            company_id,
            Some(task_id),
            &AppendRunEventBody {
                event_type: "tool_start".into(),
                phase: Some("execute".into()),
                lane: None,
                backend: None,
                model: None,
                tool_name: Some("safe_tool".into()),
                duration_ms: None,
                error_code: None,
                fallback_reason: None,
                payload: Some(json!({"input":"already public"})),
            },
        )
        .await
        .unwrap();

        let mut settlement = pool.begin().await.unwrap();
        sqlx::query("SELECT id FROM tasks WHERE id=$1 AND company_id=$2 FOR UPDATE")
            .bind(task_id)
            .bind(company_id)
            .execute(&mut *settlement)
            .await
            .unwrap();
        sqlx::query("UPDATE agent_runs SET status='settlement_pending' WHERE id=$1")
            .bind(run_id)
            .execute(&mut *settlement)
            .await
            .unwrap();
        append_tx(
            &mut settlement,
            run_id,
            company_id,
            Some(task_id),
            &AppendRunEventBody {
                event_type: "assistant_message".into(),
                phase: Some("complete".into()),
                lane: None,
                backend: None,
                model: Some("secret-model".into()),
                tool_name: None,
                duration_ms: None,
                error_code: None,
                fallback_reason: None,
                payload: Some(json!({"text":"terminal secret"})),
            },
        )
        .await
        .unwrap();

        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-pending-run-event-read-race"),
            Some(pool.clone()),
        );
        let before_commit = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            list_run_events(
                State(state.clone()),
                Path((company_id, run_id)),
                Query(RunEventsQuery {
                    after_seq: None,
                    limit: 10,
                }),
            ),
        )
        .await
        .expect("single-snapshot read must not wait on the uncommitted settlement")
        .unwrap();
        assert_eq!(before_commit.0["events"].as_array().unwrap().len(), 1);
        assert_eq!(before_commit.0["events"][0]["event_type"], "tool_start");

        settlement.commit().await.unwrap();
        let after_commit = list_run_events(
            State(state),
            Path((company_id, run_id)),
            Query(RunEventsQuery {
                after_seq: None,
                limit: 10,
            }),
        )
        .await
        .unwrap();
        assert_eq!(after_commit.0["events"].as_array().unwrap().len(), 2);
        let terminal = &after_commit.0["events"][1];
        assert_eq!(terminal["event_type"], "execution_settlement_pending");
        assert_eq!(
            terminal["payload"]["result_withheld_until_settlement"],
            true
        );
        assert!(terminal["payload"].get("text").is_none());
        assert!(terminal.get("model").is_none());
    }

    fn test_body(writer: usize) -> AppendRunEventBody {
        AppendRunEventBody {
            event_type: "proof_event".to_string(),
            phase: Some("test".to_string()),
            lane: Some("test".to_string()),
            backend: None,
            model: None,
            tool_name: None,
            duration_ms: None,
            error_code: None,
            fallback_reason: None,
            payload: Some(json!({ "writer": writer })),
        }
    }

    #[test]
    fn row_to_json_includes_action_event_schema() {
        let row = RunExecutionEventRow {
            id: Uuid::nil(),
            run_id: Uuid::nil(),
            event_seq: 1,
            event_type: "tool_complete".to_string(),
            phase: Some("done".to_string()),
            ts: chrono::Utc::now(),
            lane: Some("default".to_string()),
            backend: Some("native".to_string()),
            model: None,
            tool_name: Some("company_retrieval_program_run".to_string()),
            duration_ms: Some(12),
            error_code: None,
            fallback_reason: None,
            payload: SqlxJson(json!({"ok": true})),
        };
        let v = row_to_json(&row);
        assert_eq!(
            v.get("schema").and_then(|s| s.as_str()),
            Some(COMPANY_ACTION_EVENT_SCHEMA_V1)
        );
        assert_eq!(
            v.get("grammar").and_then(|s| s.as_str()),
            Some("operator_stream_v1")
        );
    }

    #[test]
    fn normalizes_command_output_payload_with_raw_contract() {
        let payload = normalize_payload_for_raw_output_contract(
            Some("bash"),
            Some(json!({
                "command": "git status --short",
                "stdout": " M src/lib.rs\n",
                "stderr": "warning: noisy\n"
            })),
        );

        assert_eq!(
            payload.get("raw_output").and_then(|v| v.as_str()),
            Some(" M src/lib.rs\nwarning: noisy\n")
        );
        assert_eq!(
            payload
                .get("raw_output_contract")
                .and_then(|v| v.get("raw_available"))
                .and_then(|v| v.as_bool()),
            Some(true)
        );
        assert_eq!(
            payload
                .get("raw_output_contract")
                .and_then(|v| v.get("display_preference"))
                .and_then(|v| v.as_str()),
            Some("compact_timeline")
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn concurrent_run_event_sequence_is_unique_and_gap_free(pool: PgPool) {
        const WRITERS: usize = 24;
        let (company_id, task_id, run_id) = seed_run(&pool, "run-seq-concurrent").await;
        let barrier = Arc::new(Barrier::new(WRITERS));
        let mut handles = Vec::with_capacity(WRITERS);

        for writer in 0..WRITERS {
            let pool = pool.clone();
            let barrier = Arc::clone(&barrier);
            handles.push(tokio::spawn(async move {
                barrier.wait().await;
                append(&pool, run_id, company_id, Some(task_id), &test_body(writer)).await
            }));
        }

        let mut committed = Vec::with_capacity(WRITERS);
        for handle in handles {
            committed.push(handle.await.expect("writer task must not panic"));
        }
        let failures: Vec<String> = committed
            .iter()
            .filter_map(|result| result.as_ref().err().map(ToString::to_string))
            .collect();
        assert!(
            failures.is_empty(),
            "every concurrent append must commit: {failures:?}"
        );

        let sequences: Vec<i64> = sqlx::query_scalar(
            "SELECT event_seq FROM run_execution_events WHERE run_id=$1 ORDER BY event_seq ASC",
        )
        .bind(run_id)
        .fetch_all(&pool)
        .await
        .expect("load committed run sequences");
        assert_eq!(
            sequences,
            (1..=WRITERS as i64).collect::<Vec<_>>(),
            "committed run events must be unique, monotonic, and gap-free"
        );
        let parent_counter: i64 = sqlx::query_scalar(
            "SELECT next_event_seq FROM agent_runs WHERE id=$1 AND company_id=$2 AND task_id=$3",
        )
        .bind(run_id)
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("run parent counter must exist");
        assert_eq!(parent_counter, WRITERS as i64);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn old_run_event_writer_advances_parent_before_new_append(pool: PgPool) {
        let (company_id, task_id, run_id) = seed_run(&pool, "run-seq-old-writer").await;

        let old_writer_seq: i64 = sqlx::query_scalar(
            r#"INSERT INTO run_execution_events(
                   run_id,company_id,task_id,event_seq,event_type,payload
               )
               SELECT $1,$2,$3,COALESCE(MAX(event_seq),0)+1,
                      'legacy_writer','{}'::jsonb
               FROM run_execution_events
               WHERE run_id=$1
               RETURNING event_seq"#,
        )
        .bind(run_id)
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("old writer inserts directly from child maximum");
        assert_eq!(old_writer_seq, 1);
        let counter_after_old_write: i64 =
            sqlx::query_scalar("SELECT next_event_seq FROM agent_runs WHERE id=$1")
                .bind(run_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            counter_after_old_write, old_writer_seq,
            "compatibility trigger must advance the stable parent"
        );

        let new_writer = append(&pool, run_id, company_id, Some(task_id), &test_body(1))
            .await
            .expect("new writer must not wedge after an old writer");
        assert_eq!(new_writer.event_seq, 2);
        let sequences: Vec<i64> = sqlx::query_scalar(
            "SELECT event_seq FROM run_execution_events WHERE run_id=$1 ORDER BY event_seq",
        )
        .bind(run_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(sequences, vec![1, 2]);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn nullable_run_task_binding_distinguishes_present_run_from_missing_run(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('run-seq-unbound','Unbound') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,status) VALUES($1,NULL,'running') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed unbound run");

        let present = lookup_run_task_binding(&pool, run_id, company_id)
            .await
            .expect("lookup present run")
            .expect("run row must be present");
        assert_eq!(present.task_id, None, "task binding itself is nullable");
        let missing = lookup_run_task_binding(&pool, Uuid::new_v4(), company_id)
            .await
            .expect("lookup absent run");
        assert!(
            missing.is_none(),
            "absent run remains a distinct outer None"
        );

        let event = append(&pool, run_id, company_id, present.task_id, &test_body(2))
            .await
            .expect("present unbound run accepts a run event");
        assert_eq!(event.run_id, run_id);
        let stored_task_id: Option<Uuid> =
            sqlx::query_scalar("SELECT task_id FROM run_execution_events WHERE id=$1")
                .bind(event.id)
                .fetch_one(&pool)
                .await
                .expect("stored event task binding remains null");
        assert_eq!(stored_task_id, None);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn run_event_sequence_rejects_wrong_tenant_without_consuming_sequence(pool: PgPool) {
        let (company_id, task_id, run_id) = seed_run(&pool, "run-seq-owner").await;
        let other_company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('run-seq-other','Other') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed other company");

        let result = append(
            &pool,
            run_id,
            other_company_id,
            Some(task_id),
            &test_body(0),
        )
        .await;
        assert!(
            result.is_err(),
            "wrong-tenant append must propagate an error"
        );

        let event_count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM run_execution_events WHERE run_id=$1")
                .bind(run_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        let parent_counter: i64 = sqlx::query_scalar(
            "SELECT next_event_seq FROM agent_runs WHERE id=$1 AND company_id=$2 AND task_id=$3",
        )
        .bind(run_id)
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("run parent counter must exist");
        assert_eq!(event_count, 0);
        assert_eq!(parent_counter, 0);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn caller_owned_transaction_rolls_back_event_and_parent_sequence(pool: PgPool) {
        let (company_id, task_id, run_id) =
            seed_run(&pool, "run-seq-caller-transaction-rollback").await;
        let mut tx = pool.begin().await.expect("begin caller transaction");

        let event = append_tx(&mut tx, run_id, company_id, Some(task_id), &test_body(7))
            .await
            .expect("append inside caller transaction");
        assert_eq!(event.event_seq, 1);
        tx.rollback().await.expect("roll back caller transaction");

        let event_count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM run_execution_events WHERE run_id=$1")
                .bind(run_id)
                .fetch_one(&pool)
                .await
                .expect("count committed events");
        let parent_counter: i64 =
            sqlx::query_scalar("SELECT next_event_seq FROM agent_runs WHERE id=$1")
                .bind(run_id)
                .fetch_one(&pool)
                .await
                .expect("load parent sequence");

        assert_eq!(event_count, 0, "receipt must share the caller transaction");
        assert_eq!(
            parent_counter, 0,
            "rolled-back receipt must not consume a sequence"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn mixed_version_run_writers_use_parent_first_order_and_retry_unique_race(pool: PgPool) {
        let (company_id, task_id, run_id) = seed_run(&pool, "run-seq-mixed-lock-order").await;
        let trigger_type: i16 = sqlx::query_scalar(
            r#"SELECT tgtype
               FROM pg_trigger
               WHERE tgrelid='run_execution_events'::regclass
                 AND tgname='run_execution_events_sync_parent_sequence_trg'
                 AND NOT tgisinternal"#,
        )
        .fetch_one(&pool)
        .await
        .expect("load compatibility trigger type");
        assert_eq!(
            trigger_type, 7,
            "compatibility trigger must be BEFORE INSERT FOR EACH ROW"
        );

        let mut new_writer = pool.begin().await.expect("begin new writer");
        let reserved =
            next_run_seq_for_parent_tx(&mut new_writer, run_id, company_id, Some(task_id))
                .await
                .expect("reserve parent sequence");
        assert_eq!(reserved, 1);

        let legacy_pool = pool.clone();
        let legacy_attempt = tokio::spawn(async move {
            sqlx::query_scalar::<_, i64>(
                r#"INSERT INTO run_execution_events(
                       run_id,company_id,task_id,event_seq,event_type,payload
                   )
                   SELECT $1,$2,$3,COALESCE(MAX(event_seq),0)+1,
                          'legacy_racing_writer','{}'::jsonb
                   FROM run_execution_events
                   WHERE run_id=$1
                   RETURNING event_seq"#,
            )
            .bind(run_id)
            .bind(company_id)
            .bind(task_id)
            .fetch_one(&legacy_pool)
            .await
        });
        let wait_deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            let waiter_count: i64 = sqlx::query_scalar(
                r#"SELECT count(*) FROM pg_stat_activity
                   WHERE datname=current_database()
                     AND wait_event_type='Lock'
                     AND query LIKE '%legacy_racing_writer%'"#,
            )
            .fetch_one(&pool)
            .await
            .expect("inspect legacy writer lock wait");
            if waiter_count > 0 {
                break;
            }
            assert!(
                tokio::time::Instant::now() < wait_deadline,
                "legacy writer must wait on the parent before inserting its child"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        sqlx::query(
            r#"INSERT INTO run_execution_events(
                   run_id,company_id,task_id,event_seq,event_type,payload
               ) VALUES($1,$2,$3,$4,'new_writer','{}'::jsonb)"#,
        )
        .bind(run_id)
        .bind(company_id)
        .bind(task_id)
        .bind(reserved)
        .execute(&mut *new_writer)
        .await
        .expect("new writer inserts reserved child");
        new_writer.commit().await.expect("commit new writer");

        let legacy_error = legacy_attempt
            .await
            .expect("legacy writer task must not panic")
            .expect_err("stale legacy sequence retries instead of deadlocking");
        let legacy_code = match legacy_error {
            sqlx::Error::Database(error) => error.code().map(|code| code.into_owned()),
            other => panic!("expected database uniqueness error, got {other}"),
        };
        assert_eq!(legacy_code.as_deref(), Some("23505"));

        let retried_seq: i64 = sqlx::query_scalar(
            r#"INSERT INTO run_execution_events(
                   run_id,company_id,task_id,event_seq,event_type,payload
               )
               SELECT $1,$2,$3,COALESCE(MAX(event_seq),0)+1,
                      'legacy_retry','{}'::jsonb
               FROM run_execution_events
               WHERE run_id=$1
               RETURNING event_seq"#,
        )
        .bind(run_id)
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("legacy retry commits after parent-first race");
        assert_eq!(retried_seq, 2);
    }
}
