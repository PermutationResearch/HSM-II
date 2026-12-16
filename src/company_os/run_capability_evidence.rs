//! Exact, signed-run evidence from the terminal OMP driver. Provider children
//! hold a run capability, never a general Company OS bearer or human token.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::post,
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, Row};
use uuid::Uuid;

use super::host_model_binding::{
    HostModelBinding, HOST_MODEL_BINDING_META_KEY, SOURCE_TERMINAL_SELECTED,
};
use super::run_execution_events::{append_guarded_idempotent_tx, AppendRunEventBody};
use crate::console::ConsoleState;

type ApiError = (StatusCode, Json<Value>);
const EVENT_SCHEMA: &str = "hsm.company_os.run_capability_event.v1";
const FINISH_SCHEMA: &str = "hsm.company_os.run_capability_finish.v1";

fn terminal_finish_receipt(binding: &HostModelBinding) -> Value {
    json!({
        "provider": binding.provider,
        "requested_model": binding.requested_model,
        "effective_model": binding.effective_model,
        "model_source": binding.source,
        "fallback_reason": binding.fallback_reason,
        "host_model_binding": binding,
    })
}

/// Return the binding admitted for this terminal grant. Historical terminal
/// runs may predate `meta.host_model_binding`; in that case the exact provider
/// and model come only from the already-validated, server-issued grant. The
/// grant validator also checks those claims against the run's immutable meta
/// and issuance receipt, so current company defaults or caller-supplied finish
/// fields never become model authority.
fn terminal_model_binding(
    meta: &Value,
    provider: &str,
    model: &str,
    run_id: Uuid,
    grant_id: Uuid,
) -> Result<HostModelBinding, &'static str> {
    if meta.get("provider").and_then(Value::as_str) != Some(provider)
        || meta.get("model").and_then(Value::as_str) != Some(model)
    {
        return Err("terminal_model_binding_mismatch");
    }

    let binding = match meta.get(HOST_MODEL_BINDING_META_KEY) {
        Some(value) => {
            serde_json::from_value(value.clone()).map_err(|_| "terminal_model_binding_invalid")?
        }
        None => HostModelBinding::host_selected(
            SOURCE_TERMINAL_SELECTED,
            provider,
            model,
            &format!("companyos-terminal-run-grant:{run_id}:{grant_id}"),
        )
        .map_err(|_| "terminal_model_binding_invalid")?,
    };
    binding
        .validate_for_event()
        .map_err(|_| "terminal_model_binding_invalid")?;
    if binding.source != SOURCE_TERMINAL_SELECTED
        || binding.provider != provider
        || binding.effective_model != model
    {
        return Err("terminal_model_binding_mismatch");
    }
    Ok(binding)
}

fn refusal(status: StatusCode, code: &str) -> ApiError {
    (status, Json(json!({"error": code})))
}

fn internal(error: impl std::fmt::Display) -> ApiError {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({"error": error.to_string()})),
    )
}

fn digest_ok(value: &str) -> bool {
    value.len() == 71
        && value.starts_with("sha256:")
        && value[7..]
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

#[derive(Deserialize)]
struct EvidenceBody {
    schema: String,
    grant_payload: String,
    grant_signature: String,
    event_id: Uuid,
    kind: String,
    phase: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    action_id: Option<Uuid>,
    #[serde(default)]
    authorization_receipt_id: Option<Uuid>,
    #[serde(default)]
    settlement_receipt_id: Option<Uuid>,
    #[serde(default)]
    input_digest: Option<String>,
    #[serde(default)]
    output_digest: Option<String>,
    #[serde(default)]
    duration_ms: Option<i32>,
    #[serde(default)]
    prompt_tokens: Option<i64>,
    #[serde(default)]
    completion_tokens: Option<i64>,
}

#[derive(Deserialize)]
struct FinishBody {
    schema: String,
    grant_payload: String,
    grant_signature: String,
    outcome: String,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    result_digest: Option<String>,
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id/capability-actions/events",
            post(append_event),
        )
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id/capability-actions/finish",
            post(finish_run),
        )
}

async fn lock_task_before_run(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    run_id: Uuid,
) -> Result<Option<Uuid>, ApiError> {
    let task_id: Option<Option<Uuid>> =
        sqlx::query_scalar("SELECT task_id FROM agent_runs WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(run_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(internal)?;
    let task_id = task_id.ok_or_else(|| refusal(StatusCode::NOT_FOUND, "run_not_found"))?;
    if let Some(task_id) = task_id {
        let locked: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM tasks WHERE company_id=$1 AND id=$2 FOR UPDATE")
                .bind(company_id)
                .bind(task_id)
                .fetch_optional(&mut **tx)
                .await
                .map_err(internal)?;
        if locked != Some(task_id) {
            return Err(refusal(StatusCode::CONFLICT, "run_task_missing"));
        }
    }
    Ok(task_id)
}

async fn linked_action_receipt(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    grant_id: Uuid,
    action_id: Uuid,
    receipt_id: Uuid,
    action: &str,
    name: &str,
) -> Result<Value, ApiError> {
    let row = sqlx::query(
        "SELECT payload FROM governance_events WHERE company_id=$1 AND id=$2 AND subject_type='run_capability_action' AND subject_id=$3 AND action=$4"
    ).bind(company_id).bind(receipt_id).bind(action_id.to_string()).bind(action)
        .fetch_optional(&mut **tx).await.map_err(internal)?
        .ok_or_else(|| refusal(StatusCode::CONFLICT, "terminal_action_receipt_missing"))?;
    let payload: SqlxJson<Value> = row.get("payload");
    let payload = payload.0;
    if payload.get("grant_id").and_then(Value::as_str) != Some(grant_id.to_string().as_str())
        || payload.get("run_id").and_then(Value::as_str) != Some(run_id.to_string().as_str())
        || (action != "run_capability_action_settled"
            && payload.get("tool_name").and_then(Value::as_str) != Some(name))
    {
        return Err(refusal(
            StatusCode::CONFLICT,
            "terminal_action_receipt_mismatch",
        ));
    }
    Ok(payload)
}

async fn append_event(
    State(state): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    Json(body): Json<EvidenceBody>,
) -> Result<Json<Value>, ApiError> {
    if body.schema != EVENT_SCHEMA
        || !matches!(body.kind.as_str(), "model" | "tool")
        || !matches!(
            body.phase.as_str(),
            "started" | "completed" | "failed" | "denied"
        )
        || body.name.as_deref().is_some_and(|name| {
            name.is_empty() || name.len() > 256 || name.chars().any(char::is_control)
        })
        || body
            .input_digest
            .as_deref()
            .is_some_and(|value| !digest_ok(value))
        || body
            .output_digest
            .as_deref()
            .is_some_and(|value| !digest_ok(value))
        || body.duration_ms.is_some_and(|value| value < 0)
        || body.prompt_tokens.is_some_and(|value| value < 0)
        || body.completion_tokens.is_some_and(|value| value < 0)
    {
        return Err(refusal(StatusCode::BAD_REQUEST, "terminal_event_invalid"));
    }
    if body.kind == "tool"
        && (body.action_id.is_none()
            || body.authorization_receipt_id.is_none()
            || body.name.is_none()
            || (body.phase != "denied"
                && body.phase != "started"
                && body.settlement_receipt_id.is_none()))
    {
        return Err(refusal(
            StatusCode::BAD_REQUEST,
            "terminal_tool_receipts_required",
        ));
    }
    let pool = state.company_db.as_ref().ok_or_else(super::no_db)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(internal)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let task_id = lock_task_before_run(&mut tx, company_id, run_id).await?;
    let claims = super::run_capability_actions::validate_live_grant_tx(
        &mut tx,
        company_id,
        run_id,
        &body.grant_payload,
        &body.grant_signature,
        true,
    )
    .await?;
    if !claims
        .scopes
        .iter()
        .any(|scope| scope == "company_os:tasks")
        || claims.provider != "omp"
    {
        return Err(refusal(StatusCode::FORBIDDEN, "terminal_scope_invalid"));
    }
    let run =
        sqlx::query("SELECT external_system,meta FROM agent_runs WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(run_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(internal)?;
    let system: String = run.get("external_system");
    let meta: SqlxJson<Value> = run.get("meta");
    if system != "companyos-terminal" {
        return Err(refusal(StatusCode::FORBIDDEN, "terminal_run_required"));
    }
    let binding = terminal_model_binding(
        &meta.0,
        &claims.provider,
        &claims.model,
        run_id,
        claims.grant_id,
    )
    .map_err(|code| refusal(StatusCode::CONFLICT, code))?;
    if body.kind == "tool" {
        let action_id = body.action_id.unwrap();
        let name = body.name.as_deref().unwrap();
        let auth_action = if body.phase == "denied" {
            "run_capability_action_denied"
        } else {
            "run_capability_action_allowed"
        };
        linked_action_receipt(
            &mut tx,
            company_id,
            run_id,
            claims.grant_id,
            action_id,
            body.authorization_receipt_id.unwrap(),
            auth_action,
            name,
        )
        .await?;
        if let Some(receipt_id) = body.settlement_receipt_id {
            let settlement = linked_action_receipt(
                &mut tx,
                company_id,
                run_id,
                claims.grant_id,
                action_id,
                receipt_id,
                "run_capability_action_settled",
                name,
            )
            .await?;
            if !matches!(
                (
                    body.phase.as_str(),
                    settlement.get("outcome").and_then(Value::as_str)
                ),
                ("completed", Some("success")) | ("failed", Some("error" | "cancelled"))
            ) {
                return Err(refusal(
                    StatusCode::CONFLICT,
                    "terminal_action_outcome_mismatch",
                ));
            }
        }
    }
    let idempotency_key = format!("terminal-event:{}", body.event_id);
    let event_type = format!("terminal_{}_{}", body.kind, body.phase);
    let receipt = json!({
        "provider": claims.provider,
        "requested_model": claims.model,
        "effective_model": claims.model,
        "model_source": "terminal_selected",
        "host_model_binding": binding,
        "prompt_tokens": body.prompt_tokens,
        "completion_tokens": body.completion_tokens,
        "total_tokens": body.prompt_tokens.unwrap_or(0) + body.completion_tokens.unwrap_or(0),
    });
    let event = AppendRunEventBody {
        event_type,
        phase: Some(body.phase.clone()),
        lane: Some("companyos_terminal".into()),
        backend: Some("omp".into()),
        model: Some(claims.model.clone()),
        tool_name: body.name.clone(),
        duration_ms: body.duration_ms,
        error_code: None,
        fallback_reason: None,
        payload: Some(json!({
            "idempotency_key": idempotency_key,
            "event_id": body.event_id,
            "kind": body.kind,
            "grant_id": claims.grant_id,
            "action_id": body.action_id,
            "authorization_receipt_id": body.authorization_receipt_id,
            "settlement_receipt_id": body.settlement_receipt_id,
            "input_digest": body.input_digest,
            "output_digest": body.output_digest,
            "receipt": receipt,
        })),
    };
    let (row, inserted) =
        append_guarded_idempotent_tx(&mut tx, run_id, company_id, task_id, &event)
            .await
            .map_err(internal)?;
    let receipt_id: Uuid = if inserted {
        sqlx::query_scalar(
            "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,severity,origin) VALUES($1,$2,'terminal_execution_event_recorded','agent_run',$3,$4,'info','system') RETURNING id"
        ).bind(company_id).bind(&claims.principal).bind(run_id.to_string())
            .bind(SqlxJson(json!({"grant_id":claims.grant_id,"event_id":body.event_id,"execution_event_id":row.id,"event_seq":row.event_seq})))
            .fetch_one(&mut *tx).await.map_err(internal)?
    } else {
        sqlx::query_scalar(
            "SELECT id FROM governance_events WHERE company_id=$1 AND action='terminal_execution_event_recorded' AND subject_type='agent_run' AND subject_id=$2 AND payload->>'event_id'=$3 ORDER BY created_at DESC LIMIT 1"
        ).bind(company_id).bind(run_id.to_string()).bind(body.event_id.to_string())
            .fetch_optional(&mut *tx).await.map_err(internal)?
            .ok_or_else(|| refusal(StatusCode::CONFLICT, "terminal_event_receipt_missing"))?
    };
    tx.commit().await.map_err(internal)?;
    Ok(Json(
        json!({"event_id":body.event_id,"execution_event_id":row.id,"event_seq":row.event_seq,"receipt_event_id":receipt_id,"idempotent":!inserted}),
    ))
}

async fn finish_run(
    State(state): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    Json(body): Json<FinishBody>,
) -> Result<Json<Value>, ApiError> {
    if body.schema != FINISH_SCHEMA
        || !matches!(body.outcome.as_str(), "success" | "error" | "cancelled")
        || body
            .summary
            .as_deref()
            .is_some_and(|value| value.len() > 2048)
        || body
            .result_digest
            .as_deref()
            .is_some_and(|value| !digest_ok(value))
    {
        return Err(refusal(StatusCode::BAD_REQUEST, "terminal_finish_invalid"));
    }
    let pool = state.company_db.as_ref().ok_or_else(super::no_db)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(internal)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let task_id = lock_task_before_run(&mut tx, company_id, run_id).await?;
    let claims = super::run_capability_actions::validate_live_grant_tx(
        &mut tx,
        company_id,
        run_id,
        &body.grant_payload,
        &body.grant_signature,
        true,
    )
    .await?;
    if claims.provider != "omp"
        || !claims
            .scopes
            .iter()
            .any(|scope| scope == "company_os:tasks")
    {
        return Err(refusal(StatusCode::FORBIDDEN, "terminal_scope_invalid"));
    }
    let run =
        sqlx::query("SELECT external_system,meta FROM agent_runs WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(run_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(internal)?;
    let system: String = run.get("external_system");
    if system != "companyos-terminal" {
        return Err(refusal(StatusCode::FORBIDDEN, "terminal_run_required"));
    }
    let meta: SqlxJson<Value> = run.get("meta");
    let binding = terminal_model_binding(
        &meta.0,
        &claims.provider,
        &claims.model,
        run_id,
        claims.grant_id,
    )
    .map_err(|code| refusal(StatusCode::CONFLICT, code))?;
    let receipt = terminal_finish_receipt(&binding);
    let event = AppendRunEventBody {
        event_type: "terminal_run_finished".into(),
        phase: Some(body.outcome.clone()),
        lane: Some("companyos_terminal".into()),
        backend: Some("omp".into()),
        model: Some(claims.model.clone()),
        tool_name: None,
        duration_ms: None,
        error_code: None,
        fallback_reason: binding.fallback_reason.clone(),
        payload: Some(json!({
            "grant_id": claims.grant_id,
            "result_digest": body.result_digest,
            "receipt": receipt,
        })),
    };
    let event = super::run_execution_events::append_guarded_tx(
        &mut tx, run_id, company_id, task_id, &event,
    )
    .await
    .map_err(internal)?;
    let changed = sqlx::query(
        "UPDATE agent_runs SET status=$3,finished_at=now(),summary=$4 WHERE company_id=$1 AND id=$2 AND status='running'"
    ).bind(company_id).bind(run_id).bind(&body.outcome).bind(body.summary.as_deref())
        .execute(&mut *tx).await.map_err(internal)?.rows_affected();
    if changed != 1 {
        return Err(refusal(StatusCode::CONFLICT, "terminal_run_inactive"));
    }
    let receipt_id: Uuid = sqlx::query_scalar(
        "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,severity,origin) VALUES($1,$2,'terminal_run_finished','agent_run',$3,$4,'info','system') RETURNING id"
    ).bind(company_id).bind(&claims.principal).bind(run_id.to_string())
        .bind(SqlxJson(json!({"grant_id":claims.grant_id,"status":body.outcome,"execution_event_id":event.id})))
        .fetch_one(&mut *tx).await.map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(
        json!({"run_id":run_id,"status":body.outcome,"receipt_event_id":receipt_id}),
    ))
}

#[cfg(test)]
mod tests {
    use super::{terminal_finish_receipt, HostModelBinding, SOURCE_TERMINAL_SELECTED};

    #[test]
    fn terminal_finish_receipt_preserves_the_admitted_model_authority() {
        let binding = HostModelBinding::host_selected(
            SOURCE_TERMINAL_SELECTED,
            "omp",
            "openai-codex/gpt-5.6-sol",
            "companyos-terminal:run-1",
        )
        .unwrap();

        let receipt = terminal_finish_receipt(&binding);

        assert_eq!(receipt["provider"], "omp");
        assert_eq!(receipt["requested_model"], "openai-codex/gpt-5.6-sol");
        assert_eq!(receipt["effective_model"], "openai-codex/gpt-5.6-sol");
        assert_eq!(receipt["model_source"], SOURCE_TERMINAL_SELECTED);
        assert_eq!(
            receipt["host_model_binding"],
            serde_json::to_value(binding).unwrap()
        );
    }
}
