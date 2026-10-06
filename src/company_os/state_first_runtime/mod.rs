//! Durable state-first execution seam.
//!
//! Callers prepare a turn from an already-selected RuntimePolicy and later
//! settle the model proposal. This module owns replay, optimistic fencing,
//! append-only evidence and the mutable current-state projection.

mod http;
pub(crate) use http::router;

use axum::{http::StatusCode, Json};
use company_os_core::execution_state::{
    ExecutionContextMode, ExecutionContextPolicy, ExecutionStateEngine, StateFirstFallbackPolicy,
    StateTransitionRefusal, StateTurnProposal, EXECUTION_STATE_SCHEMA_V1,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{types::Json as SqlxJson, PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

const MAX_SCHEMA_REF_BYTES: usize = 128;
const MAX_TURN_PROJECTION_BYTES: usize = 256 * 1024;

#[derive(Clone)]
pub struct StateFirstRuntime {
    pool: PgPool,
    engine: ExecutionStateEngine,
}

impl StateFirstRuntime {
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self {
            pool,
            engine: ExecutionStateEngine::default(),
        }
    }

    pub async fn prepare_turn(
        &self,
        request: PrepareTurnRequest,
    ) -> Result<PreparedTurn, StateFirstRuntimeError> {
        self.prepare_turn_inner(request, None).await
    }

    async fn prepare_turn_authorized(
        &self,
        request: PrepareTurnRequest,
        authority: &http::HttpMutationAuthority<'_>,
    ) -> Result<PreparedTurn, StateFirstRuntimeError> {
        self.prepare_turn_inner(request, Some(authority)).await
    }

    async fn prepare_turn_inner(
        &self,
        request: PrepareTurnRequest,
        authority: Option<&http::HttpMutationAuthority<'_>>,
    ) -> Result<PreparedTurn, StateFirstRuntimeError> {
        let policy = ExecutionContextPolicy::from_runtime_policy(&request.runtime_policy)
            .map_err(StateFirstRuntimeError::InvalidPolicy)?;
        if policy.mode == ExecutionContextMode::Current {
            if let Some(authority) = authority {
                let mut transaction = self.pool.begin().await?;
                authority
                    .revalidate_tx(&mut transaction, request.company_id)
                    .await
                    .map_err(StateFirstRuntimeError::Admission)?;
                transaction.rollback().await?;
            }
            return Ok(PreparedTurn {
                turn_id: None,
                mode: ExecutionContextMode::Current,
                schema_ref: None,
                state_version: 0,
                state_digest: None,
                working_state: json!({}),
                model_context: None,
            });
        }
        validate_turn_key(&request.turn_key)?;
        validate_machine_code("workflow class", &request.workflow_class)?;
        if policy.mode == ExecutionContextMode::StateFirst
            && !policy.admits_workflow_class(&request.workflow_class)
        {
            return Err(StateFirstRuntimeError::Refused {
                code: "workflow_class_not_admitted",
                reason: format!(
                    "workflow class `{}` is not admitted for state-first execution",
                    request.workflow_class
                ),
            });
        }
        if !request.authoritative.is_object() {
            return Err(StateFirstRuntimeError::Refused {
                code: "invalid_authoritative_projection",
                reason: "authoritative projection must be a JSON object".into(),
            });
        }
        let schema_ref = policy
            .schema_ref
            .clone()
            .expect("non-current policy schema was validated");
        if schema_ref.len() > MAX_SCHEMA_REF_BYTES {
            return Err(StateFirstRuntimeError::Refused {
                code: "execution_state_schema_ref_too_large",
                reason: format!(
                    "execution state schema reference is {} bytes; limit is {MAX_SCHEMA_REF_BYTES}",
                    schema_ref.len()
                ),
            });
        }
        validate_projection_size("authoritative", &request.authoritative)?;
        validate_projection_size("observation", &request.observation)?;
        let input_digest = json_digest(&json!({
            "company_id": request.company_id,
            "run_id": request.run_id,
            "turn_key": request.turn_key,
            "workflow_class": request.workflow_class,
            "mode": policy.mode,
            "schema_ref": schema_ref,
            "fallback": policy.fallback,
            "authoritative": request.authoritative,
            "observation": request.observation,
        }));
        let mut transaction = self.pool.begin().await?;
        let (actor, governance) =
            revalidate_runtime_authority_tx(&mut transaction, request.company_id, authority)
                .await?;
        let run_exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM agent_runs WHERE company_id=$1 AND id=$2)",
        )
        .bind(request.company_id)
        .bind(request.run_id)
        .fetch_one(&mut *transaction)
        .await?;
        if !run_exists {
            return Err(StateFirstRuntimeError::Refused {
                code: "run_not_found",
                reason: "run does not exist in the requested company".into(),
            });
        }
        let schema: Option<SqlxJson<Value>> = sqlx::query_scalar(
            "SELECT json_schema FROM company_execution_state_schemas WHERE schema_ref=$1",
        )
        .bind(&schema_ref)
        .fetch_optional(&mut *transaction)
        .await?;
        let schema = schema.ok_or_else(|| StateFirstRuntimeError::Refused {
            code: "execution_state_schema_missing",
            reason: format!("execution state schema `{schema_ref}` is not registered"),
        })?;
        let empty_state = json!({});
        let empty_digest = json_digest(&empty_state);
        sqlx::query(
            r#"INSERT INTO company_execution_state_heads
               (company_id,run_id,schema_ref,state_version,working_state,state_digest)
               VALUES($1,$2,$3,0,$4,$5)
               ON CONFLICT(company_id,run_id) DO NOTHING"#,
        )
        .bind(request.company_id)
        .bind(request.run_id)
        .bind(&schema_ref)
        .bind(SqlxJson(&empty_state))
        .bind(&empty_digest)
        .execute(&mut *transaction)
        .await?;
        let head = sqlx::query(
            r#"SELECT schema_ref,state_version,working_state,state_digest
               FROM company_execution_state_heads
               WHERE company_id=$1 AND run_id=$2"#,
        )
        .bind(request.company_id)
        .bind(request.run_id)
        .fetch_one(&mut *transaction)
        .await?;
        let head_schema: String = head.try_get("schema_ref")?;
        if head_schema != schema_ref {
            return Err(StateFirstRuntimeError::Refused {
                code: "execution_state_schema_conflict",
                reason: format!("run state uses schema `{head_schema}`, requested `{schema_ref}`"),
            });
        }
        let state_version: i64 = head.try_get("state_version")?;
        let working_state: SqlxJson<Value> = head.try_get("working_state")?;
        let state_digest: String = head.try_get("state_digest")?;
        let mode = mode_label(&policy.mode);
        let inserted_turn: Option<Uuid> = sqlx::query_scalar(
            r#"INSERT INTO company_execution_state_turns
               (company_id,run_id,turn_key,workflow_class,mode,schema_ref,prepared_state_version,
                prepared_state_digest,prepared_working_state,authoritative,observation,
                fallback_policy,input_digest)
               VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13)
               ON CONFLICT(company_id,run_id,turn_key) DO NOTHING
               RETURNING id"#,
        )
        .bind(request.company_id)
        .bind(request.run_id)
        .bind(&request.turn_key)
        .bind(&request.workflow_class)
        .bind(mode)
        .bind(&schema_ref)
        .bind(state_version)
        .bind(&state_digest)
        .bind(SqlxJson(&working_state.0))
        .bind(SqlxJson(&request.authoritative))
        .bind(SqlxJson(&request.observation))
        .bind(SqlxJson(&policy.fallback))
        .bind(&input_digest)
        .fetch_optional(&mut *transaction)
        .await?;
        let created = inserted_turn.is_some();
        let (turn_id, replay_working, replay_version, replay_digest) =
            if let Some(turn_id) = inserted_turn {
                (turn_id, working_state.0, state_version, state_digest)
            } else {
                let existing = sqlx::query(
                    r#"SELECT id,input_digest,prepared_working_state,
                              prepared_state_version,prepared_state_digest
                       FROM company_execution_state_turns
                       WHERE company_id=$1 AND run_id=$2 AND turn_key=$3"#,
                )
                .bind(request.company_id)
                .bind(request.run_id)
                .bind(&request.turn_key)
                .fetch_one(&mut *transaction)
                .await?;
                let existing_digest: String = existing.try_get("input_digest")?;
                if existing_digest != input_digest {
                    return Err(StateFirstRuntimeError::Refused {
                        code: "turn_idempotency_conflict",
                        reason: "turn key was already prepared with different input".into(),
                    });
                }
                let replay_working: SqlxJson<Value> = existing.try_get("prepared_working_state")?;
                (
                    existing.try_get("id")?,
                    replay_working.0,
                    existing.try_get("prepared_state_version")?,
                    existing.try_get("prepared_state_digest")?,
                )
            };
        if created {
            record_runtime_receipt_tx(
                &mut transaction,
                request.company_id,
                &actor,
                &governance,
                "execution_state_turn_prepared",
                request.run_id,
                json!({"turn_id": turn_id, "turn_key": request.turn_key, "mode": mode}),
            )
            .await?;
        }
        transaction.commit().await?;
        let state_version =
            u64::try_from(replay_version).map_err(|_| StateFirstRuntimeError::Refused {
                code: "invalid_persisted_state_version",
                reason: "persisted execution state version is negative".into(),
            })?;
        let model_context = json!({
            "schema": EXECUTION_STATE_SCHEMA_V1,
            "schema_ref": schema_ref,
            "schema_definition": schema.0,
            "working": replay_working,
            "working_version": state_version,
            "working_digest": replay_digest,
            "authoritative": request.authoritative,
            "latest_observation": request.observation,
            "response_contract": {
                "expected_state_version": state_version,
                "state_patch_ops": ["test", "add", "replace", "remove"],
                "model_owned_path": "/working"
            }
        });
        Ok(PreparedTurn {
            turn_id: Some(turn_id),
            mode: policy.mode,
            schema_ref: Some(schema_ref),
            state_version,
            state_digest: Some(replay_digest),
            working_state: replay_working,
            model_context: Some(model_context),
        })
    }

    pub async fn settle_turn(
        &self,
        request: SettleTurnRequest,
    ) -> Result<SettleTurnOutcome, StateFirstRuntimeError> {
        self.settle_turn_inner(request, None).await
    }

    async fn settle_turn_authorized(
        &self,
        request: SettleTurnRequest,
        authority: &http::HttpMutationAuthority<'_>,
    ) -> Result<SettleTurnOutcome, StateFirstRuntimeError> {
        self.settle_turn_inner(request, Some(authority)).await
    }

    async fn settle_turn_inner(
        &self,
        request: SettleTurnRequest,
        authority: Option<&http::HttpMutationAuthority<'_>>,
    ) -> Result<SettleTurnOutcome, StateFirstRuntimeError> {
        validate_turn_key(&request.turn_key)?;
        let (proposal, current_runtime_action, fallback_reason, settlement_payload) =
            match request.settlement {
                TurnSettlement::Proposal {
                    proposal,
                    current_runtime_action,
                } => {
                    let proposal_value = serde_json::to_value(&proposal)
                        .expect("state turn proposals always serialize");
                    let payload = json!({
                        "kind": "proposal",
                        "proposal": proposal_value,
                        "current_runtime_action": current_runtime_action,
                    });
                    (Some(proposal), current_runtime_action, None, payload)
                }
                TurnSettlement::TranscriptFallback { reason_code } => {
                    let payload = json!({
                        "kind": "transcript_fallback",
                        "reason_code": reason_code,
                    });
                    (None, None, Some(reason_code), payload)
                }
            };
        let settlement_digest = json_digest(&settlement_payload);
        let proposal_value = settlement_payload
            .get("proposal")
            .cloned()
            .unwrap_or(Value::Null);
        let mut transaction = self.pool.begin().await?;
        let (actor, governance) =
            revalidate_runtime_authority_tx(&mut transaction, request.company_id, authority)
                .await?;
        let turn = sqlx::query(
            r#"SELECT id,mode,prepared_state_version,prepared_state_digest,
                      prepared_working_state,fallback_policy
               FROM company_execution_state_turns
               WHERE company_id=$1 AND run_id=$2 AND turn_key=$3
               FOR SHARE"#,
        )
        .bind(request.company_id)
        .bind(request.run_id)
        .bind(&request.turn_key)
        .fetch_optional(&mut *transaction)
        .await?
        .ok_or_else(|| StateFirstRuntimeError::Refused {
            code: "turn_not_prepared",
            reason: "turn must be prepared before settlement".into(),
        })?;
        let turn_id: Uuid = turn.try_get("id")?;
        let mode_text: String = turn.try_get("mode")?;
        let mode = parse_mode(&mode_text)?;
        let fallback_policy: SqlxJson<StateFirstFallbackPolicy> =
            turn.try_get("fallback_policy")?;
        if let Some(existing) = sqlx::query(
            r#"SELECT id,status,reason_code,request_digest,detail
               FROM company_execution_state_settlements
               WHERE company_id=$1 AND run_id=$2 AND turn_id=$3"#,
        )
        .bind(request.company_id)
        .bind(request.run_id)
        .bind(turn_id)
        .fetch_optional(&mut *transaction)
        .await?
        {
            let existing_digest: String = existing.try_get("request_digest")?;
            if existing_digest != settlement_digest {
                transaction.rollback().await?;
                record_refusal(
                    &self.pool,
                    authority,
                    request.company_id,
                    request.run_id,
                    None,
                    None,
                    "settlement_idempotency_conflict",
                    "turn was already settled with different input",
                )
                .await;
                return Err(StateFirstRuntimeError::Refused {
                    code: "settlement_idempotency_conflict",
                    reason: "turn was already settled with different input".into(),
                });
            }
            let status: String = existing.try_get("status")?;
            if status == "fallback" {
                let detail: SqlxJson<Value> = existing.try_get("detail")?;
                let fallback_index = detail.0["fallback_index"]
                    .as_u64()
                    .and_then(|value| u16::try_from(value).ok())
                    .ok_or_else(|| StateFirstRuntimeError::Refused {
                        code: "invalid_fallback_receipt",
                        reason: "persisted fallback receipt is missing fallback_index".into(),
                    })?;
                let receipt = FallbackReceipt {
                    settlement_id: existing.try_get("id")?,
                    mode,
                    reason_code: existing.try_get("reason_code")?,
                    fallback_index,
                    replayed: true,
                };
                transaction.commit().await?;
                return Ok(SettleTurnOutcome::TranscriptFallback(receipt));
            }
            if status == "refused" {
                let code: String = existing.try_get("reason_code")?;
                transaction.commit().await?;
                return Err(StateFirstRuntimeError::Refused {
                    code: "turn_already_refused",
                    reason: format!("turn was already refused with reason `{code}`"),
                });
            }
        }
        if let Some(reason_code) = fallback_reason {
            validate_machine_code("fallback reason", &reason_code)?;
            if mode != ExecutionContextMode::StateFirst
                || !fallback_policy.allowed
                || !fallback_policy.reason_codes.contains(&reason_code)
            {
                transaction.rollback().await?;
                record_refusal(
                    &self.pool,
                    authority,
                    request.company_id,
                    request.run_id,
                    Some(turn_id),
                    Some(&settlement_digest),
                    "transcript_fallback_not_admitted",
                    "transcript fallback is not admitted by the prepared RuntimePolicy",
                )
                .await;
                return Err(StateFirstRuntimeError::Refused {
                    code: "transcript_fallback_not_admitted",
                    reason: "transcript fallback is not admitted by the prepared RuntimePolicy"
                        .into(),
                });
            }
            // Serialize the per-run fallback budget on the state head. Without
            // this lock, different turns could observe the same count and both
            // pass `max_per_run` concurrently.
            let _: i64 = sqlx::query_scalar(
                r#"SELECT state_version FROM company_execution_state_heads
                   WHERE company_id=$1 AND run_id=$2
                   FOR UPDATE"#,
            )
            .bind(request.company_id)
            .bind(request.run_id)
            .fetch_one(&mut *transaction)
            .await?;
            let prior_fallbacks: i64 = sqlx::query_scalar(
                r#"SELECT count(*) FROM company_execution_state_settlements
                   WHERE company_id=$1 AND run_id=$2 AND status='fallback'"#,
            )
            .bind(request.company_id)
            .bind(request.run_id)
            .fetch_one(&mut *transaction)
            .await?;
            let fallback_index = u16::try_from(prior_fallbacks + 1).map_err(|_| {
                StateFirstRuntimeError::Refused {
                    code: "transcript_fallback_limit",
                    reason: "transcript fallback counter overflowed".into(),
                }
            })?;
            if fallback_index > fallback_policy.max_per_run {
                transaction.rollback().await?;
                record_refusal(
                    &self.pool,
                    authority,
                    request.company_id,
                    request.run_id,
                    Some(turn_id),
                    Some(&settlement_digest),
                    "transcript_fallback_limit",
                    "RuntimePolicy transcript fallback limit is exhausted",
                )
                .await;
                return Err(StateFirstRuntimeError::Refused {
                    code: "transcript_fallback_limit",
                    reason: "RuntimePolicy transcript fallback limit is exhausted".into(),
                });
            }
            let settlement_id = Uuid::new_v4();
            sqlx::query(
                r#"INSERT INTO company_execution_state_settlements
                   (id,company_id,run_id,turn_id,status,reason_code,request_digest,detail)
                   VALUES($1,$2,$3,$4,'fallback',$5,$6,$7)"#,
            )
            .bind(settlement_id)
            .bind(request.company_id)
            .bind(request.run_id)
            .bind(turn_id)
            .bind(&reason_code)
            .bind(&settlement_digest)
            .bind(SqlxJson(json!({"fallback_index": fallback_index})))
            .execute(&mut *transaction)
            .await?;
            record_runtime_receipt_tx(
                &mut transaction,
                request.company_id,
                &actor,
                &governance,
                "state_first_transcript_fallback",
                request.run_id,
                json!({
                    "code": reason_code,
                    "turn_id": turn_id,
                    "fallback_index": fallback_index,
                    "max_per_run": fallback_policy.max_per_run
                }),
            )
            .await?;
            transaction.commit().await?;
            return Ok(SettleTurnOutcome::TranscriptFallback(FallbackReceipt {
                settlement_id,
                mode,
                reason_code,
                fallback_index,
                replayed: false,
            }));
        }
        if let Some(existing) = sqlx::query(
            r#"SELECT id,settlement_digest,from_version,to_version,next_digest,
                      next_working_state,action_drifted
               FROM company_execution_state_transitions
               WHERE company_id=$1 AND run_id=$2 AND turn_id=$3"#,
        )
        .bind(request.company_id)
        .bind(request.run_id)
        .bind(turn_id)
        .fetch_optional(&mut *transaction)
        .await?
        {
            let existing_digest: String = existing.try_get("settlement_digest")?;
            if existing_digest != settlement_digest {
                transaction.rollback().await?;
                record_refusal(
                    &self.pool,
                    authority,
                    request.company_id,
                    request.run_id,
                    Some(turn_id),
                    Some(&settlement_digest),
                    "settlement_idempotency_conflict",
                    "turn was already settled with a different proposal or current-runtime action",
                )
                .await;
                return Err(StateFirstRuntimeError::Refused {
                    code: "settlement_idempotency_conflict",
                    reason:
                        "turn was already settled with a different proposal or current-runtime action"
                            .into(),
                });
            }
            let from_version: i64 = existing.try_get("from_version")?;
            let to_version: i64 = existing.try_get("to_version")?;
            let next_state: SqlxJson<Value> = existing.try_get("next_working_state")?;
            let result = SettledTurn {
                transition_id: existing.try_get("id")?,
                mode,
                from_version: persisted_version(from_version)?,
                to_version: persisted_version(to_version)?,
                next_digest: existing.try_get("next_digest")?,
                next_working_state: next_state.0,
                action_drifted: existing.try_get("action_drifted")?,
                replayed: true,
            };
            transaction.commit().await?;
            return Ok(SettleTurnOutcome::Transition(result));
        }

        let head = sqlx::query(
            r#"SELECT state_version,working_state,state_digest
               FROM company_execution_state_heads
               WHERE company_id=$1 AND run_id=$2
               FOR UPDATE"#,
        )
        .bind(request.company_id)
        .bind(request.run_id)
        .fetch_one(&mut *transaction)
        .await?;
        let head_version: i64 = head.try_get("state_version")?;
        let head_state: SqlxJson<Value> = head.try_get("working_state")?;
        let head_digest: String = head.try_get("state_digest")?;
        let prepared_version: i64 = turn.try_get("prepared_state_version")?;
        let prepared_digest: String = turn.try_get("prepared_state_digest")?;
        if head_version != prepared_version || head_digest != prepared_digest {
            transaction.rollback().await?;
            record_refusal(
                &self.pool,
                authority,
                request.company_id,
                request.run_id,
                Some(turn_id),
                Some(&settlement_digest),
                "state_version_conflict",
                "execution state advanced after this turn was prepared",
            )
            .await;
            return Err(StateFirstRuntimeError::Refused {
                code: "state_version_conflict",
                reason: "execution state advanced after this turn was prepared".into(),
            });
        }
        let proposal = proposal.expect("non-fallback settlement carries a proposal");
        let transition = match self.engine.prepare_transition(
            persisted_version(head_version)?,
            &head_state.0,
            proposal,
        ) {
            Ok(transition) => transition,
            Err(error) => {
                let code = transition_refusal_code(&error);
                let reason = error.to_string();
                transaction.rollback().await?;
                record_refusal(
                    &self.pool,
                    authority,
                    request.company_id,
                    request.run_id,
                    Some(turn_id),
                    Some(&settlement_digest),
                    code,
                    &reason,
                )
                .await;
                return Err(StateFirstRuntimeError::Transition(error));
            }
        };
        let proposal_action = transition
            .proposal
            .action
            .as_ref()
            .map(|action| serde_json::to_value(action).expect("execution actions serialize"))
            .unwrap_or(Value::Null);
        let action_drifted = current_runtime_action
            .as_ref()
            .map(|current| current != &proposal_action);
        let transition_id = Uuid::new_v4();
        sqlx::query(
            r#"INSERT INTO company_execution_state_transitions
               (id,company_id,run_id,turn_id,mode,from_version,to_version,
                previous_digest,next_digest,proposal,settlement_digest,
                next_working_state,current_runtime_action,action_drifted)
               VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14)"#,
        )
        .bind(transition_id)
        .bind(request.company_id)
        .bind(request.run_id)
        .bind(turn_id)
        .bind(mode_label(&mode))
        .bind(i64::try_from(transition.from_version).map_err(|_| {
            StateFirstRuntimeError::Refused {
                code: "state_version_out_of_range",
                reason: "execution state version exceeds Postgres BIGINT".into(),
            }
        })?)
        .bind(i64::try_from(transition.to_version).map_err(|_| {
            StateFirstRuntimeError::Refused {
                code: "state_version_out_of_range",
                reason: "execution state version exceeds Postgres BIGINT".into(),
            }
        })?)
        .bind(&transition.previous_digest)
        .bind(&transition.next_digest)
        .bind(SqlxJson(&proposal_value))
        .bind(&settlement_digest)
        .bind(SqlxJson(&transition.next_working_state))
        .bind(current_runtime_action.as_ref().map(SqlxJson))
        .bind(action_drifted)
        .execute(&mut *transaction)
        .await?;
        let updated = sqlx::query(
            r#"UPDATE company_execution_state_heads
               SET state_version=$3,working_state=$4,state_digest=$5,
                   last_transition_id=$6,updated_at=clock_timestamp()
               WHERE company_id=$1 AND run_id=$2
                 AND state_version=$7 AND state_digest=$8"#,
        )
        .bind(request.company_id)
        .bind(request.run_id)
        .bind(i64::try_from(transition.to_version).expect("checked above"))
        .bind(SqlxJson(&transition.next_working_state))
        .bind(&transition.next_digest)
        .bind(transition_id)
        .bind(head_version)
        .bind(&head_digest)
        .execute(&mut *transaction)
        .await?;
        if updated.rows_affected() != 1 {
            return Err(StateFirstRuntimeError::Refused {
                code: "state_compare_and_swap_failed",
                reason: "execution state head changed during settlement".into(),
            });
        }
        sqlx::query(
            r#"INSERT INTO company_execution_state_settlements
               (company_id,run_id,turn_id,transition_id,status,request_digest)
               VALUES($1,$2,$3,$4,'validated',$5)"#,
        )
        .bind(request.company_id)
        .bind(request.run_id)
        .bind(turn_id)
        .bind(transition_id)
        .bind(&settlement_digest)
        .execute(&mut *transaction)
        .await?;
        record_runtime_receipt_tx(
            &mut transaction,
            request.company_id,
            &actor,
            &governance,
            "execution_state_turn_settled",
            request.run_id,
            json!({
                "turn_id": turn_id,
                "transition_id": transition_id,
                "from_version": transition.from_version,
                "to_version": transition.to_version,
                "action_drifted": action_drifted,
            }),
        )
        .await?;
        transaction.commit().await?;
        Ok(SettleTurnOutcome::Transition(SettledTurn {
            transition_id,
            mode,
            from_version: transition.from_version,
            to_version: transition.to_version,
            next_digest: transition.next_digest,
            next_working_state: transition.next_working_state,
            action_drifted,
            replayed: false,
        }))
    }
}

fn validate_turn_key(turn_key: &str) -> Result<(), StateFirstRuntimeError> {
    if turn_key.trim() != turn_key || turn_key.is_empty() || turn_key.len() > 256 {
        return Err(StateFirstRuntimeError::Refused {
            code: "invalid_turn_key",
            reason: "turn key must be 1-256 non-whitespace-trimmed bytes".into(),
        });
    }
    Ok(())
}

fn validate_projection_size(
    field: &'static str,
    value: &Value,
) -> Result<(), StateFirstRuntimeError> {
    let bytes = serde_json::to_vec(value)
        .expect("JSON values serialize")
        .len();
    if bytes > MAX_TURN_PROJECTION_BYTES {
        return Err(StateFirstRuntimeError::Refused {
            code: "execution_state_projection_too_large",
            reason: format!(
                "{field} execution-state projection is {bytes} bytes; limit is {MAX_TURN_PROJECTION_BYTES}"
            ),
        });
    }
    Ok(())
}

fn validate_machine_code(field: &'static str, value: &str) -> Result<(), StateFirstRuntimeError> {
    if value.len() < 3
        || value.len() > 64
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
    {
        return Err(StateFirstRuntimeError::Refused {
            code: "invalid_workflow_class",
            reason: format!("{field} must be a 3-64 byte lowercase machine code"),
        });
    }
    Ok(())
}

fn mode_label(mode: &ExecutionContextMode) -> &'static str {
    match mode {
        ExecutionContextMode::Current => "current",
        ExecutionContextMode::Shadow => "shadow",
        ExecutionContextMode::StateFirst => "state_first",
    }
}

fn parse_mode(mode: &str) -> Result<ExecutionContextMode, StateFirstRuntimeError> {
    match mode {
        "shadow" => Ok(ExecutionContextMode::Shadow),
        "state_first" => Ok(ExecutionContextMode::StateFirst),
        _ => Err(StateFirstRuntimeError::Refused {
            code: "invalid_persisted_execution_mode",
            reason: format!("unsupported persisted execution mode `{mode}`"),
        }),
    }
}

fn persisted_version(version: i64) -> Result<u64, StateFirstRuntimeError> {
    u64::try_from(version).map_err(|_| StateFirstRuntimeError::Refused {
        code: "invalid_persisted_state_version",
        reason: "persisted execution state version is negative".into(),
    })
}

fn transition_refusal_code(error: &StateTransitionRefusal) -> &'static str {
    match error {
        StateTransitionRefusal::VersionConflict { .. } => "state_version_conflict",
        StateTransitionRefusal::CurrentStateMustBeObject => "working_state_invalid",
        StateTransitionRefusal::TooManyPatchOperations { .. } => "patch_operation_limit",
        StateTransitionRefusal::TooManyEvidenceRefs { .. } => "evidence_ref_limit",
        StateTransitionRefusal::OperatorSummaryTooLarge { .. } => "operator_summary_limit",
        StateTransitionRefusal::TooManyPreconditions { .. } => "precondition_limit",
        StateTransitionRefusal::InvalidAction(_) => "invalid_action",
        StateTransitionRefusal::InvalidPatchPath(_) => "invalid_patch_path",
        StateTransitionRefusal::MissingPatchValue(_) => "missing_patch_value",
        StateTransitionRefusal::PatchTargetMissing(_) => "patch_target_missing",
        StateTransitionRefusal::PatchTestFailed(_) => "patch_test_failed",
        StateTransitionRefusal::VersionExhausted => "state_version_exhausted",
        StateTransitionRefusal::StateTooLarge { .. } => "working_state_size_limit",
    }
}

async fn revalidate_runtime_authority_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    authority: Option<&http::HttpMutationAuthority<'_>>,
) -> Result<(String, Value), StateFirstRuntimeError> {
    match authority {
        Some(authority) => authority
            .revalidate_tx(tx, company_id)
            .await
            .map_err(StateFirstRuntimeError::Admission),
        None => Ok((
            "state-first-runtime".to_owned(),
            json!({"identity": {"kind": "internal_runtime", "actor": "state-first-runtime"}}),
        )),
    }
}

async fn record_runtime_receipt_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    governance: &Value,
    action: &str,
    run_id: Uuid,
    payload: Value,
) -> Result<(), StateFirstRuntimeError> {
    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id,actor,action,subject_type,subject_id,payload,origin)
           VALUES($1,$2,$3,'agent_run',$4,$5,'system')"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(action)
    .bind(run_id.to_string())
    .bind(SqlxJson(
        crate::company_os::work_package_governance::with_governance(payload, governance),
    ))
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn record_refusal(
    pool: &PgPool,
    authority: Option<&http::HttpMutationAuthority<'_>>,
    company_id: Uuid,
    run_id: Uuid,
    turn_id: Option<Uuid>,
    request_digest: Option<&str>,
    code: &'static str,
    reason: &str,
) {
    let result: Result<(), StateFirstRuntimeError> = async {
        let mut tx = pool.begin().await?;
        let (actor, governance) =
            revalidate_runtime_authority_tx(&mut tx, company_id, authority).await?;
        if let Some(turn_id) = turn_id {
            sqlx::query(
                r#"INSERT INTO company_execution_state_settlements
               (company_id,run_id,turn_id,status,reason_code,request_digest,detail)
               VALUES($1,$2,$3,'refused',$4,$5,$6)
               ON CONFLICT(company_id,run_id,turn_id) DO NOTHING"#,
            )
            .bind(company_id)
            .bind(run_id)
            .bind(turn_id)
            .bind(code)
            .bind(
                request_digest
                    .map(str::to_owned)
                    .unwrap_or_else(|| json_digest(&json!({"code": code, "reason": reason}))),
            )
            .bind(SqlxJson(json!({"reason": reason})))
            .execute(&mut *tx)
            .await?;
        }
        record_runtime_receipt_tx(
            &mut tx,
            company_id,
            &actor,
            &governance,
            "state_transition_refused",
            run_id,
            json!({"code": code, "reason": reason, "turn_id": turn_id}),
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }
    .await;
    if let Err(error) = result {
        tracing::warn!(%company_id, %run_id, %code, %error, "state-first refusal evidence append failed");
    }
}

fn json_digest(value: &Value) -> String {
    let bytes = serde_json::to_vec(value).expect("JSON values serialize");
    format!("sha256:{:x}", Sha256::digest(bytes))
}

#[derive(Clone, Debug)]
pub struct PrepareTurnRequest {
    pub company_id: Uuid,
    pub run_id: Uuid,
    pub turn_key: String,
    pub workflow_class: String,
    pub runtime_policy: Value,
    pub authoritative: Value,
    pub observation: Value,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct PreparedTurn {
    pub turn_id: Option<Uuid>,
    pub mode: ExecutionContextMode,
    pub schema_ref: Option<String>,
    pub state_version: u64,
    pub state_digest: Option<String>,
    pub working_state: Value,
    pub model_context: Option<Value>,
}

#[derive(Clone, Debug)]
pub struct SettleTurnRequest {
    pub company_id: Uuid,
    pub run_id: Uuid,
    pub turn_key: String,
    pub settlement: TurnSettlement,
}

#[derive(Clone, Debug)]
pub enum TurnSettlement {
    Proposal {
        proposal: StateTurnProposal,
        current_runtime_action: Option<Value>,
    },
    TranscriptFallback {
        reason_code: String,
    },
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum SettleTurnOutcome {
    Transition(SettledTurn),
    TranscriptFallback(FallbackReceipt),
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct FallbackReceipt {
    pub settlement_id: Uuid,
    pub mode: ExecutionContextMode,
    pub reason_code: String,
    pub fallback_index: u16,
    pub replayed: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct SettledTurn {
    pub transition_id: Uuid,
    pub mode: ExecutionContextMode,
    pub from_version: u64,
    pub to_version: u64,
    pub next_digest: String,
    pub next_working_state: Value,
    pub action_drifted: Option<bool>,
    pub replayed: bool,
}

#[derive(Debug)]
pub enum StateFirstRuntimeError {
    Admission((StatusCode, Json<Value>)),
    InvalidPolicy(String),
    Refused { code: &'static str, reason: String },
    Transition(StateTransitionRefusal),
    Database(sqlx::Error),
}

impl std::fmt::Display for StateFirstRuntimeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Admission((status, _)) => {
                write!(formatter, "state-first admission refused ({status})")
            }
            Self::InvalidPolicy(reason) => write!(formatter, "invalid RuntimePolicy: {reason}"),
            Self::Refused { code, reason } => {
                write!(formatter, "state-first refused ({code}): {reason}")
            }
            Self::Transition(error) => write!(formatter, "state transition refused: {error}"),
            Self::Database(error) => write!(formatter, "state-first database error: {error}"),
        }
    }
}

impl std::error::Error for StateFirstRuntimeError {}

impl From<sqlx::Error> for StateFirstRuntimeError {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error)
    }
}

impl From<StateTransitionRefusal> for StateFirstRuntimeError {
    fn from(error: StateTransitionRefusal) -> Self {
        Self::Transition(error)
    }
}

#[cfg(test)]
mod tests;
