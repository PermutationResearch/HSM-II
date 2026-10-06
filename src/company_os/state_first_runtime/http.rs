use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
    Json, Router,
};
use company_os_core::execution_state::StateTurnProposal;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::{
    company_os::{
        http_api::VerifiedMutationAdmission, runtime_policy_activation,
        work_package_governance::SCOPE_TASKS,
    },
    console::ConsoleState,
};

use super::{
    PrepareTurnRequest, SettleTurnRequest, StateFirstRuntime, StateFirstRuntimeError,
    TurnSettlement,
};

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/runs/:run_id/execution-state/prepare",
            post(prepare_turn),
        )
        .route(
            "/api/company/companies/:company_id/runs/:run_id/execution-state/settle",
            post(settle_turn),
        )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PrepareBody {
    turn_key: String,
    workflow_class: String,
    observation: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SettleBody {
    turn_key: String,
    #[serde(default)]
    proposal: Option<StateTurnProposal>,
    #[serde(default)]
    current_runtime_action: Option<Value>,
    #[serde(default)]
    transcript_fallback_reason: Option<String>,
}

async fn prepare_turn(
    State(state): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<PrepareBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = state
        .company_db
        .as_ref()
        .ok_or_else(crate::company_os::no_db)?;
    admission.require_company(company_id)?;
    let runtime_policy =
        runtime_policy_activation::active_runtime_policy_document(pool, company_id)
            .await
            .map_err(|error| crate::company_os::db_err("load state-first RuntimePolicy", error))?
            .map(|(_, document)| document)
            .unwrap_or_else(|| json!({}));
    let authoritative = authoritative_projection(pool, company_id, run_id).await?;
    let prepared = StateFirstRuntime::new(pool.clone())
        .prepare_turn_authorized(
            PrepareTurnRequest {
                company_id,
                run_id,
                turn_key: body.turn_key,
                workflow_class: body.workflow_class,
                runtime_policy,
                authoritative,
                observation: body.observation,
            },
            &HttpMutationAuthority {
                headers: &headers,
                admission: &admission,
            },
        )
        .await
        .map_err(runtime_error)?;
    Ok(Json(json!({
        "schema": "hsm.company_os.execution-state.prepare.v1",
        "prepared": prepared
    })))
}

async fn settle_turn(
    State(state): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<SettleBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = state
        .company_db
        .as_ref()
        .ok_or_else(crate::company_os::no_db)?;
    admission.require_company(company_id)?;
    let settlement = match (body.proposal, body.transcript_fallback_reason) {
        (Some(proposal), None) => TurnSettlement::Proposal {
            proposal,
            current_runtime_action: body.current_runtime_action,
        },
        (None, Some(reason_code)) if body.current_runtime_action.is_none() => {
            TurnSettlement::TranscriptFallback { reason_code }
        }
        _ => {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": "invalid_state_first_settlement",
                    "message": "provide exactly one of proposal or transcript_fallback_reason; fallback cannot carry current_runtime_action"
                })),
            ));
        }
    };
    let outcome = StateFirstRuntime::new(pool.clone())
        .settle_turn_authorized(
            SettleTurnRequest {
                company_id,
                run_id,
                turn_key: body.turn_key,
                settlement,
            },
            &HttpMutationAuthority {
                headers: &headers,
                admission: &admission,
            },
        )
        .await
        .map_err(runtime_error)?;
    Ok(Json(json!({
        "schema": "hsm.company_os.execution-state.settle.v1",
        "settlement": outcome
    })))
}

pub(super) struct HttpMutationAuthority<'a> {
    headers: &'a HeaderMap,
    admission: &'a VerifiedMutationAdmission,
}

impl HttpMutationAuthority<'_> {
    pub(super) async fn revalidate_tx(
        &self,
        transaction: &mut Transaction<'_, Postgres>,
        company_id: Uuid,
    ) -> Result<(String, Value), (StatusCode, Json<Value>)> {
        self.admission.require_company(company_id)?;
        crate::company_os::http_api::lock_mutation_authority_tx(
            transaction,
            company_id,
            SCOPE_TASKS,
        )
        .await?;
        crate::company_os::http_api::revalidate_mutation_admission_tx(
            transaction,
            self.headers,
            self.admission,
            SCOPE_TASKS,
        )
        .await
    }
}

async fn authoritative_projection(
    pool: &PgPool,
    company_id: Uuid,
    run_id: Uuid,
) -> Result<Value, (StatusCode, Json<Value>)> {
    let projection: Option<SqlxJson<Value>> = sqlx::query_scalar(
        r#"SELECT jsonb_build_object(
              'schema','hsm.company_os.execution-authority.v1',
              'run',jsonb_build_object(
                  'id',run.id,'status',run.status,'task_id',run.task_id,
                  'started_at',run.started_at,'finished_at',run.finished_at),
              'task',CASE WHEN task.id IS NULL THEN NULL ELSE jsonb_build_object(
                  'id',task.id,'state',task.state,'title',task.title,
                  'priority',task.priority,'checked_out_by',task.checked_out_by,
                  'checked_out_until',task.checked_out_until) END,
              'beads',COALESCE((
                  SELECT jsonb_agg(item.value) FROM (
                      SELECT jsonb_build_object(
                          'bead_id',corr.bead_id,'phase',corr.phase,
                          'outcome',corr.outcome,'run_id',corr.run_id) AS value
                      FROM bead_task_correlations corr
                      WHERE corr.company_id=run.company_id AND corr.task_id=run.task_id
                      ORDER BY corr.created_at DESC LIMIT 40
                  ) item
              ),'[]'::jsonb),
              'workflow_frames',COALESCE((
                  SELECT jsonb_agg(item.value) FROM (
                      SELECT jsonb_build_object(
                          'frame_id',frame.id,'node_id',frame.node_id,
                          'node_kind',frame.node_kind,'status',frame.status,
                          'attempt',frame.attempt,'approval_request_id',frame.approval_request_id) AS value
                      FROM company_workflow_frames frame
                      WHERE frame.company_id=run.company_id
                        AND (frame.workflow_run_id=run.id OR frame.node_run_id=run.id)
                      ORDER BY frame.created_at DESC LIMIT 40
                  ) item
              ),'[]'::jsonb),
              'pending_approvals',COALESCE((
                  SELECT jsonb_agg(item.value) FROM (
                      SELECT jsonb_build_object(
                          'id',approval.id,'risk_domain',approval.risk_domain,
                          'risk_level',approval.risk_level,'action_type',approval.action_type,
                          'subject_type',approval.subject_type,'subject_id',approval.subject_id,
                          'status',approval.status,'expires_at',approval.expires_at) AS value
                      FROM company_approval_requests approval
                      WHERE approval.company_id=run.company_id AND approval.status='pending'
                        AND approval.subject_id IN (run.id::text,COALESCE(run.task_id::text,''))
                      ORDER BY approval.created_at DESC LIMIT 40
                  ) item
              ),'[]'::jsonb)
          )
          FROM agent_runs run
          LEFT JOIN tasks task
            ON task.company_id=run.company_id AND task.id=run.task_id
          WHERE run.company_id=$1 AND run.id=$2"#,
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_optional(pool)
    .await
    .map_err(|error| crate::company_os::db_err("project state-first authority", error))?;
    projection.map(|value| value.0).ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({"error":"agent run not found"})),
        )
    })
}

fn runtime_error(error: StateFirstRuntimeError) -> (StatusCode, Json<Value>) {
    let error = match error {
        StateFirstRuntimeError::Admission(response) => return response,
        other => other,
    };
    let (status, code) = match &error {
        StateFirstRuntimeError::Admission(_) => unreachable!("admission handled above"),
        StateFirstRuntimeError::InvalidPolicy(_) => {
            (StatusCode::CONFLICT, "invalid_execution_context_policy")
        }
        StateFirstRuntimeError::Refused { code, .. }
            if matches!(*code, "run_not_found" | "turn_not_prepared") =>
        {
            (StatusCode::NOT_FOUND, *code)
        }
        StateFirstRuntimeError::Refused { code, .. } => (StatusCode::CONFLICT, *code),
        StateFirstRuntimeError::Transition(_) => {
            (StatusCode::UNPROCESSABLE_ENTITY, "state_transition_refused")
        }
        StateFirstRuntimeError::Database(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "state_first_database_error",
        ),
    };
    (
        status,
        Json(json!({"error": code, "message": error.to_string()})),
    )
}
