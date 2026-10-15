use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
    Json, Router,
};
use company_os_core::execution_state::StateTurnProposal;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::{
    company_os::{http_api::VerifiedMutationAdmission, work_package_governance::SCOPE_TASKS},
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
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| crate::company_os::db_err("begin execution-state prepare", error))?;
    crate::company_os::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_TASKS)
        .await?;
    let (actor, governance) = crate::company_os::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        SCOPE_TASKS,
    )
    .await?;
    let runtime_policy: Option<SqlxJson<Value>> = sqlx::query_scalar(
        "SELECT policy FROM runtime_policy_versions WHERE company_id=$1 AND is_active=true ORDER BY activated_at DESC LIMIT 1",
    ).bind(company_id).fetch_optional(&mut *tx).await
        .map_err(|error| crate::company_os::db_err("load state-first RuntimePolicy", error))?;
    let runtime_policy = runtime_policy
        .map(|policy| policy.0)
        .unwrap_or_else(|| json!({}));
    let authoritative = authoritative_projection(&mut tx, company_id, run_id).await?;
    let (mut tx, prepared) = StateFirstRuntime::new(pool.clone())
        .prepare_turn_tx(
            tx,
            PrepareTurnRequest {
                company_id,
                run_id,
                turn_key: body.turn_key.clone(),
                workflow_class: body.workflow_class,
                runtime_policy,
                authoritative,
                observation: body.observation,
            },
        )
        .await
        .map_err(runtime_error)?;
    record_state_first_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        &governance,
        "execution_state_prepared",
        run_id,
        &body.turn_key,
        serde_json::to_value(&prepared).expect("prepared state serializes"),
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| crate::company_os::db_err("commit execution-state prepare", error))?;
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
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| crate::company_os::db_err("begin execution-state settle", error))?;
    crate::company_os::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_TASKS)
        .await?;
    let (actor, governance) = crate::company_os::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        SCOPE_TASKS,
    )
    .await?;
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
    let (mut tx, outcome) = StateFirstRuntime::new(pool.clone())
        .settle_turn_tx(
            tx,
            SettleTurnRequest {
                company_id,
                run_id,
                turn_key: body.turn_key.clone(),
                settlement,
            },
        )
        .await
        .map_err(runtime_error)?;
    match outcome {
        super::SettleTurnTxOutcome::Settled(outcome) => {
            record_state_first_receipt_tx(
                &mut tx,
                company_id,
                &actor,
                &governance,
                "execution_state_settled",
                run_id,
                &body.turn_key,
                serde_json::to_value(&outcome).expect("settlement outcome serializes"),
            )
            .await?;
            tx.commit().await.map_err(|error| {
                crate::company_os::db_err("commit execution-state settle", error)
            })?;
            Ok(Json(json!({
                "schema": "hsm.company_os.execution-state.settle.v1",
                "settlement": outcome
            })))
        }
        super::SettleTurnTxOutcome::Refused {
            error,
            turn_id,
            request_digest,
        } => {
            let (code, reason) = super::refusal_details(&error);
            super::record_refused_settlement_tx(
                &mut tx,
                company_id,
                run_id,
                turn_id,
                request_digest.as_deref(),
                code,
                &reason,
            )
            .await
            .map_err(runtime_error)?;
            record_state_first_refusal_receipt_tx(
                &mut tx,
                company_id,
                &actor,
                &governance,
                run_id,
                &body.turn_key,
                turn_id,
                code,
                &reason,
            )
            .await?;
            let response = runtime_error(error);
            tx.commit().await.map_err(|error| {
                crate::company_os::db_err("commit execution-state refusal", error)
            })?;
            Err(response)
        }
    }
}

async fn record_state_first_receipt_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    actor: &str,
    governance: &Value,
    action: &str,
    run_id: Uuid,
    turn_key: &str,
    outcome: Value,
) -> Result<(), (StatusCode, Json<Value>)> {
    super::super::tool_catalog::record_governed_receipt_tx(
        tx,
        company_id,
        actor,
        action,
        "agent_run",
        &run_id.to_string(),
        json!({
            "schema": "hsm.company_os.execution_state_mutation.v1",
            "run_id": run_id, "turn_key": turn_key, "outcome": outcome,
        }),
        governance,
    )
    .await
}

async fn record_state_first_refusal_receipt_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    actor: &str,
    governance: &Value,
    run_id: Uuid,
    turn_key: &str,
    turn_id: Option<Uuid>,
    code: &str,
    reason: &str,
) -> Result<(), (StatusCode, Json<Value>)> {
    super::super::tool_catalog::record_governed_receipt_tx(
        tx,
        company_id,
        actor,
        "state_transition_refused",
        "agent_run",
        &run_id.to_string(),
        json!({
            "schema": "hsm.company_os.execution_state.refusal.v1",
            "run_id": run_id,
            "turn_key": turn_key,
            "turn_id": turn_id,
            "code": code,
            "reason": reason,
        }),
        governance,
    )
    .await
}

async fn authoritative_projection(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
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
    .fetch_optional(&mut **tx)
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
    let (status, code) = match &error {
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

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;
    use serde_json::json;
    use sqlx::PgPool;

    async fn company_and_run(pool: &PgPool) -> (Uuid, Uuid) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id",
        )
        .bind(format!("state-first-http-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company");
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'state-first http',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("task");
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,status) VALUES($1,$2,'running') RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(pool)
        .await
        .expect("run");
        (company_id, run_id)
    }

    async fn admitted_operator(
        pool: &PgPool,
        company_id: Uuid,
    ) -> (
        HeaderMap,
        super::super::super::http_api::VerifiedMutationAdmission,
    ) {
        let actor = "state-first-operator";
        let principal_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'worker','active') RETURNING id",
        )
        .bind(company_id)
        .bind(actor)
        .fetch_one(pool)
        .await
        .expect("operator");
        let raw_token = format!("hsmp_state_first_operator_{company_id}");
        sqlx::query(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,$2,$3,'test','company_agent',$4)",
        )
        .bind(company_id)
        .bind(actor)
        .bind(super::super::super::work_package_governance::hash_principal_token(
            &raw_token,
        ))
        .bind(principal_id)
        .execute(pool)
        .await
        .expect("operator token");
        let grantor_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'state-first-root','owner','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("grantor");
        sqlx::query(
            r#"INSERT INTO company_delegations(
                   company_id,grantor,grantee,action_scope,expires_at,
                   grantor_kind,grantor_id,grantee_kind,grantee_id
               ) VALUES($1,'state-first-root',$2,'company_os:tasks',now()+interval '1 hour',
                        'company_agent',$3,'company_agent',$4)"#,
        )
        .bind(company_id)
        .bind(actor)
        .bind(grantor_id)
        .bind(principal_id)
        .execute(pool)
        .await
        .expect("operator task scope");

        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            HeaderValue::from_str(&raw_token).expect("principal token header"),
        );
        (
            headers,
            super::super::super::http_api::VerifiedMutationAdmission {
                company_id,
                actor: actor.to_owned(),
                platform_authority: false,
            },
        )
    }

    async fn activate_state_first_policy(pool: &PgPool, company_id: Uuid) {
        sqlx::query(
            r#"INSERT INTO runtime_policy_versions
               (company_id,version,title,policy,evidence,activated_by,is_active)
               VALUES($1,'state-first-http-test','State-first HTTP test',$2,'{}','test',true)"#,
        )
        .bind(company_id)
        .bind(SqlxJson(json!({
            "execution_context": {
                "mode": "state_first",
                "schema_ref": "engineering-verification.v1",
                "workflow_classes": ["engineering_verification"],
                "fallback": {
                    "allowed": true,
                    "max_per_run": 1,
                    "reason_codes": ["schema_missing_required_fact"]
                }
            }
        })))
        .execute(pool)
        .await
        .expect("activate state-first test policy");
    }

    async fn install_state_first_success_receipt_failure(pool: &PgPool) {
        sqlx::query(
            r#"CREATE FUNCTION public.state_first_success_receipt_test_abort()
               RETURNS trigger LANGUAGE plpgsql AS $$
               BEGIN
                   IF NEW.actor='state-first-operator'
                      AND NEW.action IN ('execution_state_prepared','execution_state_settled') THEN
                       RAISE EXCEPTION 'forced state-first success receipt failure';
                   END IF;
                   RETURN NEW;
               END
               $$"#,
        )
        .execute(pool)
        .await
        .expect("install state-first receipt failure trigger function");
        sqlx::query(
            r#"CREATE TRIGGER state_first_success_receipt_test_abort
               BEFORE INSERT ON governance_events_stored
               FOR EACH ROW EXECUTE FUNCTION public.state_first_success_receipt_test_abort()"#,
        )
        .execute(pool)
        .await
        .expect("install state-first receipt failure trigger");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn revoked_admission_cannot_prepare_a_state_first_turn(pool: PgPool) {
        let (company_id, run_id) = company_and_run(&pool).await;
        activate_state_first_policy(&pool, company_id).await;
        let (headers, admission) = admitted_operator(&pool, company_id).await;
        let revoked = sqlx::query(
            "UPDATE company_principal_tokens SET status='revoked' WHERE company_id=$1 AND principal='state-first-operator'",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("revoke token after admission");
        assert_eq!(revoked.rows_affected(), 1);

        let result = prepare_turn(
            State(crate::console::ConsoleState::new(
                std::path::PathBuf::from("/tmp/state-first-http-revoked-admission"),
                Some(pool.clone()),
            )),
            Path((company_id, run_id)),
            headers,
            Extension(admission),
            Json(PrepareBody {
                turn_key: "revoked-turn".into(),
                workflow_class: "engineering_verification".into(),
                observation: json!({"kind": "tool_result"}),
            }),
        )
        .await
        .expect_err("handler revalidation rejects a token revoked after admission");
        assert_eq!(result.0, StatusCode::UNAUTHORIZED);

        let (head_count, turn_count, receipt_count): (i64, i64, i64) = sqlx::query_as(
            r#"SELECT
                 (SELECT count(*) FROM company_execution_state_heads WHERE company_id=$1 AND run_id=$2),
                 (SELECT count(*) FROM company_execution_state_turns WHERE company_id=$1 AND run_id=$2),
                 (SELECT count(*) FROM governance_events WHERE company_id=$1 AND actor='state-first-operator'
                    AND action='execution_state_prepared' AND subject_id=$2::text)"#,
        )
        .bind(company_id)
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("inspect revoked preparation");
        assert_eq!((head_count, turn_count, receipt_count), (0, 0, 0));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn revoked_admission_cannot_settle_a_state_first_turn(pool: PgPool) {
        let (company_id, run_id) = company_and_run(&pool).await;
        StateFirstRuntime::new(pool.clone())
            .prepare_turn(PrepareTurnRequest {
                company_id,
                run_id,
                turn_key: "revoked-settle-turn".into(),
                workflow_class: "engineering_verification".into(),
                runtime_policy: json!({
                    "execution_context": {
                        "mode": "state_first",
                        "schema_ref": "engineering-verification.v1",
                        "workflow_classes": ["engineering_verification"],
                        "fallback": {
                            "allowed": true,
                            "max_per_run": 1,
                            "reason_codes": ["schema_missing_required_fact"]
                        }
                    }
                }),
                authoritative: json!({}),
                observation: json!({"kind": "tool_result"}),
            })
            .await
            .expect("prepare turn before token revocation");
        let (headers, admission) = admitted_operator(&pool, company_id).await;
        let revoked = sqlx::query(
            "UPDATE company_principal_tokens SET status='revoked' WHERE company_id=$1 AND principal='state-first-operator'",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("revoke token after admission");
        assert_eq!(revoked.rows_affected(), 1);

        let result = settle_turn(
            State(crate::console::ConsoleState::new(
                std::path::PathBuf::from("/tmp/state-first-http-revoked-settlement"),
                Some(pool.clone()),
            )),
            Path((company_id, run_id)),
            headers,
            Extension(admission),
            Json(SettleBody {
                turn_key: "revoked-settle-turn".into(),
                proposal: Some(StateTurnProposal {
                    expected_state_version: 0,
                    state_patch: vec![company_os_core::execution_state::StatePatchOperation {
                        op: company_os_core::execution_state::PatchKind::Add,
                        path: "/working/checks".into(),
                        value: Some(json!({"focused": "passed"})),
                    }],
                    action: None,
                    preconditions: vec![],
                    evidence_refs: vec!["run-output:focused".into()],
                    operator_summary: "Focused verification passed.".into(),
                }),
                current_runtime_action: Some(Value::Null),
                transcript_fallback_reason: None,
            }),
        )
        .await
        .expect_err("handler revalidation rejects a token revoked after admission");
        assert_eq!(result.0, StatusCode::UNAUTHORIZED);

        let (state_version, transition_count, settlement_count, receipt_count):
            (i64, i64, i64, i64) = sqlx::query_as(
            r#"SELECT head.state_version,
                      (SELECT count(*) FROM company_execution_state_transitions transition
                       WHERE transition.company_id=head.company_id AND transition.run_id=head.run_id),
                      (SELECT count(*) FROM company_execution_state_settlements settlement
                       WHERE settlement.company_id=head.company_id AND settlement.run_id=head.run_id),
                      (SELECT count(*) FROM governance_events receipt WHERE receipt.company_id=head.company_id
                       AND receipt.actor='state-first-operator' AND receipt.action='execution_state_settled'
                       AND receipt.subject_id=head.run_id::text)
               FROM company_execution_state_heads head
               WHERE head.company_id=$1 AND head.run_id=$2"#,
        )
        .bind(company_id)
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("inspect revoked settlement");
        assert_eq!(state_version, 0);
        assert_eq!(
            (transition_count, settlement_count, receipt_count),
            (0, 0, 0)
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn failed_prepare_success_receipt_rolls_back_state_first_head_and_turn(pool: PgPool) {
        let (company_id, run_id) = company_and_run(&pool).await;
        activate_state_first_policy(&pool, company_id).await;
        let (headers, admission) = admitted_operator(&pool, company_id).await;
        install_state_first_success_receipt_failure(&pool).await;

        let result = prepare_turn(
            State(crate::console::ConsoleState::new(
                std::path::PathBuf::from("/tmp/state-first-http-prepare-receipt-failure"),
                Some(pool.clone()),
            )),
            Path((company_id, run_id)),
            headers,
            Extension(admission),
            Json(PrepareBody {
                turn_key: "receipt-failure-turn".into(),
                workflow_class: "engineering_verification".into(),
                observation: json!({"kind": "tool_result"}),
            }),
        )
        .await
        .expect_err("success receipt failure aborts state-first preparation");
        assert_eq!(result.0, StatusCode::INTERNAL_SERVER_ERROR);

        let (head_count, turn_count, receipt_count): (i64, i64, i64) = sqlx::query_as(
            r#"SELECT
                 (SELECT count(*) FROM company_execution_state_heads WHERE company_id=$1 AND run_id=$2),
                 (SELECT count(*) FROM company_execution_state_turns WHERE company_id=$1 AND run_id=$2
                    AND turn_key='receipt-failure-turn'),
                 (SELECT count(*) FROM governance_events WHERE company_id=$1 AND actor='state-first-operator'
                    AND action='execution_state_prepared' AND subject_id=$2::text)"#,
        )
        .bind(company_id)
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("inspect rolled-back preparation");
        assert_eq!((head_count, turn_count, receipt_count), (0, 0, 0));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn failed_settle_success_receipt_rolls_back_transition_and_settlement(pool: PgPool) {
        let (company_id, run_id) = company_and_run(&pool).await;
        let runtime = StateFirstRuntime::new(pool.clone());
        runtime
            .prepare_turn(PrepareTurnRequest {
                company_id,
                run_id,
                turn_key: "settle-receipt-failure".into(),
                workflow_class: "engineering_verification".into(),
                runtime_policy: json!({
                    "execution_context": {
                        "mode": "state_first",
                        "schema_ref": "engineering-verification.v1",
                        "workflow_classes": ["engineering_verification"],
                        "fallback": {
                            "allowed": true,
                            "max_per_run": 1,
                            "reason_codes": ["schema_missing_required_fact"]
                        }
                    }
                }),
                authoritative: json!({}),
                observation: json!({"kind": "tool_result"}),
            })
            .await
            .expect("prepare before HTTP settlement");
        let (headers, admission) = admitted_operator(&pool, company_id).await;
        install_state_first_success_receipt_failure(&pool).await;
        let proposal = StateTurnProposal {
            expected_state_version: 0,
            state_patch: vec![company_os_core::execution_state::StatePatchOperation {
                op: company_os_core::execution_state::PatchKind::Add,
                path: "/working/checks".into(),
                value: Some(json!({"focused": "passed"})),
            }],
            action: None,
            preconditions: vec![],
            evidence_refs: vec!["run-output:focused".into()],
            operator_summary: "Focused verification passed.".into(),
        };

        let result = settle_turn(
            State(crate::console::ConsoleState::new(
                std::path::PathBuf::from("/tmp/state-first-http-settle-receipt-failure"),
                Some(pool.clone()),
            )),
            Path((company_id, run_id)),
            headers,
            Extension(admission),
            Json(SettleBody {
                turn_key: "settle-receipt-failure".into(),
                proposal: Some(proposal),
                current_runtime_action: Some(Value::Null),
                transcript_fallback_reason: None,
            }),
        )
        .await
        .expect_err("success receipt failure aborts state-first settlement");
        assert_eq!(result.0, StatusCode::INTERNAL_SERVER_ERROR);

        let (turn_id, transition_count, settlement_count, receipt_count):
            (Uuid, i64, i64, i64) = sqlx::query_as(
            r#"SELECT turn.id,
                      (SELECT count(*) FROM company_execution_state_transitions transition
                       WHERE transition.company_id=turn.company_id AND transition.run_id=turn.run_id),
                      (SELECT count(*) FROM company_execution_state_settlements settlement
                       WHERE settlement.company_id=turn.company_id AND settlement.run_id=turn.run_id),
                      (SELECT count(*) FROM governance_events receipt WHERE receipt.company_id=turn.company_id
                       AND receipt.actor='state-first-operator' AND receipt.action='execution_state_settled'
                       AND receipt.subject_id=turn.run_id::text)
               FROM company_execution_state_turns turn
               WHERE turn.company_id=$1 AND turn.run_id=$2 AND turn.turn_key='settle-receipt-failure'"#,
        )
        .bind(company_id)
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("inspect rolled-back settlement");
        let state_version: i64 = sqlx::query_scalar(
            "SELECT state_version FROM company_execution_state_heads WHERE company_id=$1 AND run_id=$2",
        )
        .bind(company_id)
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("state head remains at its prepared version");
        let persisted_settlement_for_turn: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_execution_state_settlements WHERE company_id=$1 AND run_id=$2 AND turn_id=$3",
        )
        .bind(company_id)
        .bind(run_id)
        .bind(turn_id)
        .fetch_one(&pool)
        .await
        .expect("inspect settlement row");
        assert_eq!(transition_count, 0);
        assert_eq!(settlement_count, 0);
        assert_eq!(persisted_settlement_for_turn, 0);
        assert_eq!(state_version, 0);
        assert_eq!(receipt_count, 0);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn refused_http_settlement_receipt_shares_the_authority_transaction(pool: PgPool) {
        let (company_id, run_id) = company_and_run(&pool).await;
        let runtime = StateFirstRuntime::new(pool.clone());
        let policy = json!({
            "execution_context": {
                "mode": "state_first",
                "schema_ref": "engineering-verification.v1",
                "workflow_classes": ["engineering_verification"],
                "fallback": {
                    "allowed": true,
                    "max_per_run": 1,
                    "reason_codes": ["schema_missing_required_fact"]
                }
            }
        });
        for turn_key in ["turn-http-admitted", "turn-http-refused"] {
            runtime
                .prepare_turn(PrepareTurnRequest {
                    company_id,
                    run_id,
                    turn_key: turn_key.into(),
                    workflow_class: "engineering_verification".into(),
                    runtime_policy: policy.clone(),
                    authoritative: json!({}),
                    observation: json!({"kind": "tool_result"}),
                })
                .await
                .expect("prepare state-first turn");
        }
        runtime
            .settle_turn(SettleTurnRequest {
                company_id,
                run_id,
                turn_key: "turn-http-admitted".into(),
                settlement: TurnSettlement::TranscriptFallback {
                    reason_code: "schema_missing_required_fact".into(),
                },
            })
            .await
            .expect("commit first admitted fallback");

        let (headers, admission) = admitted_operator(&pool, company_id).await;
        let refused = settle_turn(
            State(crate::console::ConsoleState::new(
                std::path::PathBuf::from("/tmp/state-first-http-refusal"),
                Some(pool.clone()),
            )),
            Path((company_id, run_id)),
            headers,
            Extension(admission),
            Json(SettleBody {
                turn_key: "turn-http-refused".into(),
                proposal: None,
                current_runtime_action: None,
                transcript_fallback_reason: Some("schema_missing_required_fact".into()),
            }),
        )
        .await
        .expect_err("fallback beyond the run budget is refused");
        assert_eq!(refused.0, StatusCode::CONFLICT);
        assert_eq!(refused.1 .0["error"], "transcript_fallback_limit");

        let refusal: (String, String, String, SqlxJson<Value>) = sqlx::query_as(
            r#"SELECT settlement.xmin::text,receipt.xmin::text,receipt.actor,receipt.payload
               FROM company_execution_state_settlements settlement
               JOIN governance_events_stored receipt
                 ON receipt.company_id=settlement.company_id
                AND receipt.action='state_transition_refused'
                AND receipt.subject_type='agent_run'
                AND receipt.subject_id=settlement.run_id::text
                AND receipt.payload->>'turn_id'=settlement.turn_id::text
               WHERE settlement.company_id=$1 AND settlement.run_id=$2
                 AND settlement.turn_id=(
                     SELECT id FROM company_execution_state_turns
                      WHERE company_id=$1 AND run_id=$2 AND turn_key='turn-http-refused'
                 ) AND settlement.status='refused'
                 AND receipt.payload->>'code'='transcript_fallback_limit'"#,
        )
        .bind(company_id)
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("refusal settlement and receipt commit together");
        assert_eq!(refusal.0, refusal.1, "both rows share one transaction id");
        assert_eq!(refusal.2, "state-first-operator");
        assert_eq!(refusal.3 .0["code"], "transcript_fallback_limit");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn failed_actor_bound_refusal_receipt_rolls_back_refused_settlement(pool: PgPool) {
        let (company_id, run_id) = company_and_run(&pool).await;
        let runtime = StateFirstRuntime::new(pool.clone());
        let policy = json!({
            "execution_context": {
                "mode": "state_first",
                "schema_ref": "engineering-verification.v1",
                "workflow_classes": ["engineering_verification"],
                "fallback": {
                    "allowed": true,
                    "max_per_run": 1,
                    "reason_codes": ["schema_missing_required_fact"]
                }
            }
        });
        for turn_key in ["turn-http-admitted", "turn-http-receipt-failure"] {
            runtime
                .prepare_turn(PrepareTurnRequest {
                    company_id,
                    run_id,
                    turn_key: turn_key.into(),
                    workflow_class: "engineering_verification".into(),
                    runtime_policy: policy.clone(),
                    authoritative: json!({}),
                    observation: json!({"kind": "tool_result"}),
                })
                .await
                .expect("prepare state-first turn");
        }
        runtime
            .settle_turn(SettleTurnRequest {
                company_id,
                run_id,
                turn_key: "turn-http-admitted".into(),
                settlement: TurnSettlement::TranscriptFallback {
                    reason_code: "schema_missing_required_fact".into(),
                },
            })
            .await
            .expect("commit first admitted fallback");

        sqlx::query(
            r#"CREATE FUNCTION public.state_first_refusal_receipt_test_abort()
               RETURNS trigger LANGUAGE plpgsql AS $$
               BEGIN
                   IF NEW.action='state_transition_refused'
                      AND NEW.actor='state-first-operator' THEN
                       RAISE EXCEPTION 'forced refusal receipt failure';
                   END IF;
                   RETURN NEW;
               END
               $$"#,
        )
        .execute(&pool)
        .await
        .expect("install refusal-receipt failure trigger function");
        sqlx::query(
            r#"CREATE TRIGGER state_first_refusal_receipt_test_abort
               BEFORE INSERT ON governance_events_stored
               FOR EACH ROW EXECUTE FUNCTION public.state_first_refusal_receipt_test_abort()"#,
        )
        .execute(&pool)
        .await
        .expect("install refusal-receipt failure trigger");

        let (headers, admission) = admitted_operator(&pool, company_id).await;
        let refused = settle_turn(
            State(crate::console::ConsoleState::new(
                std::path::PathBuf::from("/tmp/state-first-http-receipt-failure"),
                Some(pool.clone()),
            )),
            Path((company_id, run_id)),
            headers,
            Extension(admission),
            Json(SettleBody {
                turn_key: "turn-http-receipt-failure".into(),
                proposal: None,
                current_runtime_action: None,
                transcript_fallback_reason: Some("schema_missing_required_fact".into()),
            }),
        )
        .await
        .expect_err("receipt insertion failure aborts refusal settlement");
        assert_eq!(refused.0, StatusCode::INTERNAL_SERVER_ERROR);

        let persisted_refusals: i64 = sqlx::query_scalar(
            r#"SELECT count(*) FROM company_execution_state_settlements
               WHERE company_id=$1 AND run_id=$2 AND status='refused'
                 AND turn_id=(SELECT id FROM company_execution_state_turns
                              WHERE company_id=$1 AND run_id=$2
                                AND turn_key='turn-http-receipt-failure')"#,
        )
        .bind(company_id)
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("inspect rolled-back refusal settlement");
        assert_eq!(persisted_refusals, 0);
        let persisted_receipts: i64 = sqlx::query_scalar(
            r#"SELECT count(*) FROM governance_events
               WHERE company_id=$1 AND action='state_transition_refused'
                 AND actor='state-first-operator' AND subject_id=$2"#,
        )
        .bind(company_id)
        .bind(run_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("inspect rolled-back refusal receipt");
        assert_eq!(persisted_receipts, 0);
    }
}
