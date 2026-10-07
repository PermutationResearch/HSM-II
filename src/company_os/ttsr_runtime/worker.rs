use async_trait::async_trait;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::PgPool;
use std::time::Duration;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{
    run_allowlisted_ttsr, GovernedTtsrInvocation, IsolatedWorkspaceBinding,
    OwnedTrainerProcessAdapter, TtsrAdapter, TtsrDatasetSplitReceipt, TtsrDurableLedger, TtsrError,
    TtsrRuntimeError, TtsrSessionOutcome, TtsrSessionRequest, TtsrTrainerAllowlist,
    TtsrWorkspaceRevalidator,
};
use crate::company_os::ttsr::{
    destruction_receipt_valid, EphemeralDestructionReceipt, EphemeralDestructionRequest,
};

const CLAIM_LEASE_SECONDS: i32 = 60;
const STALE_SECONDS: i32 = 60;
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(15);
const HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone)]
struct PgWorkspaceBroker {
    pool: PgPool,
}

#[async_trait]
impl TtsrWorkspaceRevalidator for PgWorkspaceBroker {
    async fn revalidate(
        &self,
        invocation: &GovernedTtsrInvocation,
    ) -> Result<IsolatedWorkspaceBinding, String> {
        let mut tx =
            company_os_core::database::begin_tenant_transaction(&self.pool, invocation.company_id)
                .await
                .map_err(|error| format!("TTSR broker revalidation begin failed: {error}"))?;
        let clone: Option<(Uuid, Uuid, String, i64, String)> = sqlx::query_as(
            r#"SELECT task_id,run_id,agent_id,generation,content_digest
                 FROM company_vcs_broker_workspace_clones
                WHERE company_id=$1 AND clone_workspace_slug=$2 AND state='created'"#,
        )
        .bind(invocation.company_id)
        .bind(&invocation.workspace_slug)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| format!("TTSR broker clone lookup failed: {error}"))?;
        let (task_id, run_id, agent_id, generation, content_digest) =
            clone.ok_or("TTSR broker clone is unavailable")?;
        if run_id != invocation.run_id {
            return Err("TTSR broker clone changed run binding".to_owned());
        }
        let base_content_digest = format!("sha256:{content_digest}");
        let isolation_receipt_digest: Option<String> = sqlx::query_scalar(
            r#"SELECT payload->>'receipt_digest'
                 FROM governance_events
                WHERE company_id=$1 AND action='subagent_workspace_isolated'
                  AND payload->>'workspace_slug'=$2
                  AND payload->>'run_id'=$3
                  AND payload->>'workspace_generation'=$4
                  AND payload->>'base_content_digest'=$5
                ORDER BY created_at DESC,id DESC LIMIT 1"#,
        )
        .bind(invocation.company_id)
        .bind(&invocation.workspace_slug)
        .bind(invocation.run_id.to_string())
        .bind(generation.to_string())
        .bind(&base_content_digest)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| format!("TTSR broker receipt lookup failed: {error}"))?;
        tx.commit()
            .await
            .map_err(|error| format!("TTSR broker revalidation commit failed: {error}"))?;
        let isolation_receipt_digest = isolation_receipt_digest
            .filter(|digest| super::valid_sha256(digest))
            .ok_or("TTSR broker isolation receipt is unavailable")?;
        let canonical_root = crate::company_os::coding_worker_runtime::resolve_branch_workspace(
            &self.pool,
            invocation.company_id,
            task_id,
            invocation.run_id,
            &agent_id,
            &invocation.workspace_slug,
        )
        .await?;
        let generation = u64::try_from(generation)
            .map_err(|_| "TTSR broker workspace generation is invalid".to_owned())?;
        Ok(IsolatedWorkspaceBinding::from_broker_revalidation(
            invocation.workspace_slug.clone(),
            canonical_root,
            isolation_receipt_digest,
            base_content_digest,
            generation,
        ))
    }
}

#[derive(Clone)]
struct PgTtsrLedger {
    pool: PgPool,
    worker_id: String,
    claim_token: String,
}

impl PgTtsrLedger {
    async fn record_failure_text(
        &self,
        invocation: &GovernedTtsrInvocation,
        message: &str,
    ) -> Result<(), String> {
        let message = crate::company_os::work_package_governance::redact_text(message);
        let message = message.chars().take(1_000).collect::<String>();
        let mut tx =
            company_os_core::database::begin_tenant_transaction(&self.pool, invocation.company_id)
                .await
                .map_err(|error| format!("TTSR failure begin failed: {error}"))?;
        let settled: bool =
            sqlx::query_scalar("SELECT company_fail_ttsr_execution($1,$2,$3,$4,$5)")
                .bind(invocation.company_id)
                .bind(invocation.session_id)
                .bind(&self.worker_id)
                .bind(&self.claim_token)
                .bind(&message)
                .fetch_one(&mut *tx)
                .await
                .map_err(|error| format!("TTSR failure settlement failed: {error}"))?;
        if settled {
            insert_event(
                &mut tx,
                invocation.company_id,
                invocation.session_id,
                "failed",
                &self.worker_id,
                json!({"error":message,"cleanup_state":"pending"}),
            )
            .await?;
        } else {
            return Err("TTSR worker lost its session claim before failure settlement".to_owned());
        }
        tx.commit()
            .await
            .map_err(|error| format!("TTSR failure commit failed: {error}"))
    }

    async fn heartbeat_execution(
        &self,
        invocation: &GovernedTtsrInvocation,
    ) -> Result<bool, String> {
        let mut tx =
            company_os_core::database::begin_tenant_transaction(&self.pool, invocation.company_id)
                .await
                .map_err(|error| format!("TTSR heartbeat begin failed: {error}"))?;
        let heartbeat: Option<(bool, bool)> = sqlx::query_as(
            "SELECT active,cancel_requested FROM company_heartbeat_ttsr_claim($1,$2,$3,$4,'execution',$5)",
        )
        .bind(invocation.company_id)
        .bind(invocation.session_id)
        .bind(&self.worker_id)
        .bind(&self.claim_token)
        .bind(CLAIM_LEASE_SECONDS)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| format!("TTSR heartbeat failed: {error}"))?;
        tx.commit()
            .await
            .map_err(|error| format!("TTSR heartbeat commit failed: {error}"))?;
        heartbeat
            .filter(|(active, _)| *active)
            .map(|(_, cancel_requested)| cancel_requested)
            .ok_or_else(|| "TTSR worker lost its session claim".to_owned())
    }

    async fn heartbeat_cleanup(&self, invocation: &GovernedTtsrInvocation) -> Result<(), String> {
        let mut tx =
            company_os_core::database::begin_tenant_transaction(&self.pool, invocation.company_id)
                .await
                .map_err(|error| format!("TTSR cleanup heartbeat begin failed: {error}"))?;
        let heartbeat: Option<(bool, bool)> = sqlx::query_as(
            "SELECT active,cancel_requested FROM company_heartbeat_ttsr_claim($1,$2,$3,$4,'cleanup',$5)",
        )
        .bind(invocation.company_id)
        .bind(invocation.session_id)
        .bind(&self.worker_id)
        .bind(&self.claim_token)
        .bind(CLAIM_LEASE_SECONDS)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| format!("TTSR cleanup heartbeat failed: {error}"))?;
        tx.commit()
            .await
            .map_err(|error| format!("TTSR cleanup heartbeat commit failed: {error}"))?;
        if heartbeat.is_some_and(|(active, _)| active) {
            Ok(())
        } else {
            Err("TTSR cleanup worker lost its session claim".to_owned())
        }
    }

    async fn heartbeat_release(&self, invocation: &GovernedTtsrInvocation) -> Result<(), String> {
        let mut tx =
            company_os_core::database::begin_tenant_transaction(&self.pool, invocation.company_id)
                .await
                .map_err(|error| format!("TTSR release heartbeat begin failed: {error}"))?;
        let heartbeat: Option<(bool, bool)> = sqlx::query_as(
            "SELECT active,cancel_requested FROM company_heartbeat_ttsr_claim($1,$2,$3,$4,'release',$5)",
        )
        .bind(invocation.company_id)
        .bind(invocation.session_id)
        .bind(&self.worker_id)
        .bind(&self.claim_token)
        .bind(CLAIM_LEASE_SECONDS)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| format!("TTSR release heartbeat failed: {error}"))?;
        tx.commit()
            .await
            .map_err(|error| format!("TTSR release heartbeat commit failed: {error}"))?;
        if heartbeat.is_some_and(|(active, _)| active) {
            Ok(())
        } else {
            Err("TTSR workspace release worker lost its session claim".to_owned())
        }
    }

    async fn settle_release(
        &self,
        invocation: &GovernedTtsrInvocation,
        release_outcome: &str,
    ) -> Result<(), String> {
        let mut tx =
            company_os_core::database::begin_tenant_transaction(&self.pool, invocation.company_id)
                .await
                .map_err(|error| format!("TTSR release settlement begin failed: {error}"))?;
        let settled: bool =
            sqlx::query_scalar("SELECT company_settle_ttsr_workspace_release($1,$2,$3,$4)")
                .bind(invocation.company_id)
                .bind(invocation.session_id)
                .bind(&self.worker_id)
                .bind(&self.claim_token)
                .fetch_one(&mut *tx)
                .await
                .map_err(|error| format!("TTSR release settlement failed: {error}"))?;
        if !settled {
            return Err("TTSR workspace release claim changed before settlement".to_owned());
        }
        insert_event(
            &mut tx,
            invocation.company_id,
            invocation.session_id,
            "workspace_released",
            &self.worker_id,
            json!({"release_outcome":release_outcome}),
        )
        .await?;
        tx.commit()
            .await
            .map_err(|error| format!("TTSR release settlement commit failed: {error}"))
    }

    async fn record_cancelled(&self, invocation: &GovernedTtsrInvocation) -> Result<(), String> {
        let mut tx =
            company_os_core::database::begin_tenant_transaction(&self.pool, invocation.company_id)
                .await
                .map_err(|error| format!("TTSR cancellation settlement begin failed: {error}"))?;
        let settled: bool =
            sqlx::query_scalar("SELECT company_settle_ttsr_cancellation($1,$2,$3,$4)")
                .bind(invocation.company_id)
                .bind(invocation.session_id)
                .bind(&self.worker_id)
                .bind(&self.claim_token)
                .fetch_one(&mut *tx)
                .await
                .map_err(|error| format!("TTSR cancellation settlement failed: {error}"))?;
        if !settled {
            return Err("TTSR cancellation claim changed before settlement".to_owned());
        }
        insert_event(
            &mut tx,
            invocation.company_id,
            invocation.session_id,
            "cancelled",
            &self.worker_id,
            json!({"cleanup_state":"pending"}),
        )
        .await?;
        tx.commit()
            .await
            .map_err(|error| format!("TTSR cancellation settlement commit failed: {error}"))
    }

    async fn settle_recovery(
        &self,
        invocation: &GovernedTtsrInvocation,
        receipt: &EphemeralDestructionReceipt,
    ) -> Result<(), String> {
        let receipt_json = serde_json::to_value(receipt)
            .map_err(|_| "TTSR recovery receipt serialization failed".to_owned())?;
        let mut tx =
            company_os_core::database::begin_tenant_transaction(&self.pool, invocation.company_id)
                .await
                .map_err(|error| format!("TTSR recovery settlement begin failed: {error}"))?;
        let settled: bool =
            sqlx::query_scalar("SELECT company_settle_ttsr_cleanup($1,$2,$3,$4,$5,$6)")
                .bind(invocation.company_id)
                .bind(invocation.session_id)
                .bind(&self.worker_id)
                .bind(&self.claim_token)
                .bind(&receipt.workspace_isolation_receipt_digest)
                .bind(SqlxJson(receipt_json))
                .fetch_one(&mut *tx)
                .await
                .map_err(|error| format!("TTSR recovery settlement failed: {error}"))?;
        if !settled {
            return Err("TTSR recovery claim changed before settlement".to_owned());
        }
        insert_event(
            &mut tx,
            invocation.company_id,
            invocation.session_id,
            "cleanup_recovered",
            &self.worker_id,
            json!({
                "destruction_evidence_digest":receipt.evidence_digest,
                "workspace_isolation_receipt_digest":receipt.workspace_isolation_receipt_digest
            }),
        )
        .await?;
        tx.commit()
            .await
            .map_err(|error| format!("TTSR recovery settlement commit failed: {error}"))
    }
}

#[async_trait]
impl TtsrDurableLedger for PgTtsrLedger {
    async fn arm_cleanup(
        &self,
        invocation: &GovernedTtsrInvocation,
        request: &TtsrSessionRequest,
        dataset_receipt: &TtsrDatasetSplitReceipt,
        trainer_policy_digest: &str,
    ) -> Result<(), String> {
        let mut tx =
            company_os_core::database::begin_tenant_transaction(&self.pool, invocation.company_id)
                .await
                .map_err(|error| format!("TTSR cleanup verification begin failed: {error}"))?;
        let armed: bool =
            sqlx::query_scalar("SELECT company_arm_ttsr_cleanup($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)")
                .bind(invocation.company_id)
                .bind(invocation.session_id)
                .bind(&self.worker_id)
                .bind(&self.claim_token)
                .bind(invocation.run_id)
                .bind(trainer_policy_digest)
                .bind(&dataset_receipt.evidence_digest)
                .bind(&request.prompt_binding.student_prompt_receipt_digest)
                .bind(&request.prompt_binding.teacher_prompt_receipt_digest)
                .bind(&request.workspace_binding.isolation_receipt_digest)
                .fetch_one(&mut *tx)
                .await
                .map_err(|error| format!("TTSR cleanup verification failed: {error}"))?;
        if !armed {
            return Err("TTSR cleanup obligation was not durably armed".to_owned());
        }
        insert_event(
            &mut tx,
            invocation.company_id,
            invocation.session_id,
            "invocation_revalidated",
            &self.worker_id,
            json!({
                "trainer_policy_digest":trainer_policy_digest,
                "dataset_evidence_digest":dataset_receipt.evidence_digest,
                "workspace_isolation_receipt_digest":request.workspace_binding.isolation_receipt_digest,
                "base_content_digest":request.workspace_binding.base_content_digest,
                "workspace_generation":request.workspace_binding.generation
            }),
        )
        .await?;
        tx.commit()
            .await
            .map_err(|error| format!("TTSR cleanup verification commit failed: {error}"))
    }

    async fn settle(
        &self,
        invocation: &GovernedTtsrInvocation,
        outcome: &TtsrSessionOutcome,
    ) -> Result<(), String> {
        let destruction = outcome
            .destruction
            .as_ref()
            .filter(|receipt| receipt.destroyed)
            .ok_or("TTSR terminal outcome has no destruction receipt")?;
        let outcome_json = serde_json::to_value(outcome)
            .map_err(|_| "TTSR outcome serialization failed".to_owned())?;
        let destruction_json = serde_json::to_value(destruction)
            .map_err(|_| "TTSR destruction receipt serialization failed".to_owned())?;
        let mut tx =
            company_os_core::database::begin_tenant_transaction(&self.pool, invocation.company_id)
                .await
                .map_err(|error| format!("TTSR terminal settlement begin failed: {error}"))?;
        let settled: bool =
            sqlx::query_scalar("SELECT company_settle_ttsr_success($1,$2,$3,$4,$5,$6)")
                .bind(invocation.company_id)
                .bind(invocation.session_id)
                .bind(&self.worker_id)
                .bind(&self.claim_token)
                .bind(SqlxJson(outcome_json))
                .bind(SqlxJson(destruction_json))
                .fetch_one(&mut *tx)
                .await
                .map_err(|error| format!("TTSR terminal settlement failed: {error}"))?;
        if !settled {
            return Err("TTSR terminal claim changed before settlement".to_owned());
        }
        insert_event(
            &mut tx,
            invocation.company_id,
            invocation.session_id,
            "succeeded",
            &self.worker_id,
            json!({
                "status":format!("{:?}",outcome.status),
                "destruction_evidence_digest":destruction.evidence_digest
            }),
        )
        .await?;
        tx.commit()
            .await
            .map_err(|error| format!("TTSR terminal settlement commit failed: {error}"))
    }

    async fn record_failure(
        &self,
        invocation: &GovernedTtsrInvocation,
        error: &TtsrError,
    ) -> Result<(), String> {
        self.record_failure_text(invocation, runtime_execution_error(error))
            .await
    }
}

async fn insert_event(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    session_id: Uuid,
    event_type: &str,
    actor: &str,
    evidence: Value,
) -> Result<(), String> {
    sqlx::query(
        r#"INSERT INTO company_ttsr_session_events(
               company_id,session_id,event_type,authenticated_actor,evidence)
           VALUES($1,$2,$3,$4,$5)"#,
    )
    .bind(company_id)
    .bind(session_id)
    .bind(event_type)
    .bind(actor)
    .bind(SqlxJson(json!({
        "schema":"company_os.ttsr.session_event.v1",
        "evidence":evidence
    })))
    .execute(&mut **tx)
    .await
    .map_err(|error| format!("TTSR event insert failed: {error}"))?;
    Ok(())
}

fn runtime_execution_error(error: &TtsrError) -> &'static str {
    match error {
        TtsrError::InvalidRequest(_) => "TTSR request failed runtime revalidation",
        TtsrError::DatasetOverlap => "TTSR dataset overlap reached the runtime boundary",
        TtsrError::AdapterFailure(_) => "TTSR trainer adapter failed",
        TtsrError::InvalidEvidence(_) => "TTSR trainer returned invalid evidence",
        TtsrError::EphemeralStateLeak => "TTSR ephemeral cleanup was not confirmed",
    }
}

fn runtime_error_class(error: &TtsrRuntimeError) -> &'static str {
    match error {
        TtsrRuntimeError::Admission(_) => "TTSR invocation admission failed",
        TtsrRuntimeError::Broker(_) => "TTSR broker revalidation failed",
        TtsrRuntimeError::Ledger(_) => "TTSR durable ledger operation failed",
        TtsrRuntimeError::Execution(error) => runtime_execution_error(error),
    }
}

struct ClaimedTtsrInvocation {
    invocation: GovernedTtsrInvocation,
    claim_token: String,
}

async fn claim(
    pool: &PgPool,
    function: &str,
    worker_id: &str,
) -> Result<Option<ClaimedTtsrInvocation>, String> {
    let sql = match function {
        "execution" => {
            "SELECT company_id,session_id,invocation,claim_token FROM company_claim_next_ttsr_execution($1,$2)"
        }
        "cleanup" => {
            "SELECT company_id,session_id,invocation,claim_token FROM company_claim_next_ttsr_cleanup($1,$2,$3)"
        }
        "release" => {
            "SELECT company_id,session_id,invocation,claim_token FROM company_claim_next_ttsr_workspace_release($1,$2)"
        }
        _ => return Err("invalid TTSR worker claim kind".to_owned()),
    };
    let row: Option<(Uuid, Uuid, SqlxJson<Value>, String)> = if function == "cleanup" {
        sqlx::query_as(sql)
            .bind(worker_id)
            .bind(STALE_SECONDS)
            .bind(CLAIM_LEASE_SECONDS)
            .fetch_optional(pool)
            .await
    } else {
        sqlx::query_as(sql)
            .bind(worker_id)
            .bind(CLAIM_LEASE_SECONDS)
            .fetch_optional(pool)
            .await
    }
    .map_err(|error| format!("TTSR worker claim failed: {error}"))?;
    let Some((company_id, session_id, invocation, claim_token)) = row else {
        return Ok(None);
    };
    let invocation = serde_json::from_value::<GovernedTtsrInvocation>(invocation.0)
        .map_err(|_| "persisted TTSR invocation is invalid".to_owned())?;
    if invocation.company_id != company_id || invocation.session_id != session_id {
        return Err("persisted TTSR invocation identity changed".to_owned());
    }
    if claim_token.len() != 64 || !claim_token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("TTSR claim capability is invalid".to_owned());
    }
    Ok(Some(ClaimedTtsrInvocation {
        invocation,
        claim_token,
    }))
}

async fn run_release(
    pool: &PgPool,
    worker_id: &str,
    claimed: ClaimedTtsrInvocation,
) -> Result<(), String> {
    let ClaimedTtsrInvocation {
        invocation,
        claim_token,
    } = claimed;
    let ledger = PgTtsrLedger {
        pool: pool.clone(),
        worker_id: worker_id.to_owned(),
        claim_token,
    };
    let release_work = async {
        let outcome = crate::company_os::workspace_lease::release_ttsr_workspace(
            pool,
            invocation.company_id,
            invocation.session_id,
            &invocation.workspace_slug,
            worker_id,
            &ledger.claim_token,
            &invocation.authenticated_actor,
        )
        .await?;
        ledger.settle_release(&invocation, outcome).await
    };
    let mut release_work = Box::pin(release_work);
    loop {
        tokio::select! {
            result = &mut release_work => return result,
            _ = tokio::time::sleep(HEARTBEAT_INTERVAL) => {
                match tokio::time::timeout(
                    HEARTBEAT_TIMEOUT,
                    ledger.heartbeat_release(&invocation),
                ).await {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        drop(release_work);
                        return Err(error);
                    }
                    Err(_) => {
                        drop(release_work);
                        return Err("TTSR workspace release heartbeat timed out".to_owned());
                    }
                }
            }
        }
    }
}

async fn run_execution(
    pool: &PgPool,
    worker_id: &str,
    allowlist: &TtsrTrainerAllowlist,
    claimed: ClaimedTtsrInvocation,
) -> Result<(), String> {
    let ClaimedTtsrInvocation {
        invocation,
        claim_token,
    } = claimed;
    let broker = PgWorkspaceBroker { pool: pool.clone() };
    let ledger = PgTtsrLedger {
        pool: pool.clone(),
        worker_id: worker_id.to_owned(),
        claim_token,
    };
    let mut execution = Box::pin(run_allowlisted_ttsr(
        invocation.clone(),
        allowlist,
        &broker,
        &ledger,
    ));
    let result = loop {
        tokio::select! {
            result = &mut execution => break result,
            _ = tokio::time::sleep(HEARTBEAT_INTERVAL) => {
                match tokio::time::timeout(
                    HEARTBEAT_TIMEOUT,
                    ledger.heartbeat_execution(&invocation),
                ).await {
                    Ok(Ok(false)) => {}
                    Ok(Ok(true)) => {
                        drop(execution);
                        ledger.record_cancelled(&invocation).await?;
                        return Err("TTSR governed cancellation completed; cleanup remains pending".to_owned());
                    }
                    Ok(Err(error)) => {
                        drop(execution);
                        if let Err(ledger_error) = ledger.record_failure_text(
                            &invocation,
                            "TTSR execution authority was lost before terminal settlement",
                        ).await {
                            tracing::warn!(
                                target: "hsm_ttsr",
                                session_id = %invocation.session_id,
                                error = %ledger_error,
                                "failed to record TTSR execution-authority-lost failure to ledger"
                            );
                        }
                        return Err(error);
                    }
                    Err(_) => {
                        drop(execution);
                        if let Err(ledger_error) = ledger.record_failure_text(
                            &invocation,
                            "TTSR execution heartbeat timed out before lease renewal",
                        ).await {
                            tracing::warn!(
                                target: "hsm_ttsr",
                                session_id = %invocation.session_id,
                                error = %ledger_error,
                                "failed to record TTSR heartbeat-timeout failure to ledger"
                            );
                        }
                        return Err("TTSR execution heartbeat timed out".to_owned());
                    }
                }
            }
        }
    };
    match result {
        Ok(_) => Ok(()),
        Err(error @ TtsrRuntimeError::Execution(_)) => Err(runtime_error_class(&error).to_owned()),
        Err(error) => {
            let class = runtime_error_class(&error);
            ledger.record_failure_text(&invocation, class).await?;
            Err(class.to_owned())
        }
    }
}

async fn run_cleanup(
    pool: &PgPool,
    worker_id: &str,
    claimed: ClaimedTtsrInvocation,
) -> Result<(), String> {
    let ClaimedTtsrInvocation {
        invocation,
        claim_token,
    } = claimed;
    let ledger = PgTtsrLedger {
        pool: pool.clone(),
        worker_id: worker_id.to_owned(),
        claim_token,
    };
    let broker = PgWorkspaceBroker { pool: pool.clone() };
    let cleanup_work = async {
        super::validate_trainer_policy(&invocation.trainer_policy)
            .map_err(|_| "persisted TTSR recovery trainer policy is invalid".to_owned())?;
        let persisted_policy_digest = super::digest_json(&invocation.trainer_policy)
            .map_err(|_| "persisted TTSR recovery trainer policy cannot be digested".to_owned())?;
        if invocation.trainer_policy.key != invocation.trainer_key
            || invocation.trainer_policy.revision != invocation.trainer_revision
            || persisted_policy_digest != invocation.trainer_policy_digest
        {
            return Err("persisted TTSR recovery trainer policy identity changed".to_owned());
        }
        let workspace_binding = broker.revalidate(&invocation).await?;
        let adapter = OwnedTrainerProcessAdapter::new_pinned(
            &invocation.trainer_policy.executable,
            &invocation.trainer_policy.executable_digest,
            invocation.trainer_policy.arguments.clone(),
            invocation.trainer_policy.algorithm.clone(),
            Duration::from_secs(invocation.trainer_policy.timeout_seconds),
        )
        .map_err(|_| "TTSR recovery trainer configuration is invalid".to_owned())?;
        let request = EphemeralDestructionRequest {
            session_id: invocation.session_id,
            workspace_binding,
            updates: Vec::new(),
        };
        let receipt = adapter
            .destroy_ephemeral_state(&request)
            .await
            .map_err(|_| "TTSR recovery destruction failed".to_owned())?;
        if !destruction_receipt_valid(&request, &receipt) {
            return Err("TTSR recovery destruction receipt is invalid".to_owned());
        }
        ledger.settle_recovery(&invocation, &receipt).await
    };
    let mut cleanup_work = Box::pin(cleanup_work);
    loop {
        tokio::select! {
            result = &mut cleanup_work => return result,
            _ = tokio::time::sleep(HEARTBEAT_INTERVAL) => {
                match tokio::time::timeout(
                    HEARTBEAT_TIMEOUT,
                    ledger.heartbeat_cleanup(&invocation),
                ).await {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        drop(cleanup_work);
                        return Err(error);
                    }
                    Err(_) => {
                        drop(cleanup_work);
                        return Err("TTSR cleanup heartbeat timed out".to_owned());
                    }
                }
            }
        }
    }
}

async fn worker_tick(
    pool: &PgPool,
    worker_id: &str,
    allowlist: Option<&TtsrTrainerAllowlist>,
) -> Result<(), String> {
    if let Some(invocation) = claim(pool, "cleanup", worker_id).await? {
        return run_cleanup(pool, worker_id, invocation).await;
    }
    if let Some(invocation) = claim(pool, "release", worker_id).await? {
        return run_release(pool, worker_id, invocation).await;
    }
    if let Some(allowlist) = allowlist {
        if let Some(invocation) = claim(pool, "execution", worker_id).await? {
            return run_execution(pool, worker_id, allowlist, invocation).await;
        }
    }
    Ok(())
}

pub fn start_worker(state: ConsoleState) -> Option<tokio::task::JoinHandle<()>> {
    let disabled = |key: &str| {
        matches!(
            std::env::var(key)
                .unwrap_or_else(|_| "1".to_owned())
                .trim()
                .to_ascii_lowercase()
                .as_str(),
            "0" | "false" | "no" | "off"
        )
    };
    if disabled("HSM_OPTIONAL_BACKGROUND_WORKERS") || disabled("HSM_TTSR_WORKER") {
        tracing::info!(target: "hsm_ttsr", "governed TTSR worker disabled by configuration");
        return None;
    }
    let pool = state.company_db.clone()?;
    let worker_id = format!("ttsr-worker-{}", Uuid::new_v4().simple());
    Some(crate::company_os::worker_supervisor::spawn_supervised_loop(
        "governed-ttsr",
        move || {
            let pool = pool.clone();
            let worker_id = worker_id.clone();
            async move {
                let mut allowlist_was_active = None;
                loop {
                    // Deployment policy is revocable without a process restart.
                    // Reload before every execution-claim opportunity while
                    // leaving cleanup and workspace release available when it
                    // is absent or invalid.
                    let allowlist = TtsrTrainerAllowlist::from_environment().ok();
                    let allowlist_is_active = allowlist.is_some();
                    if allowlist_was_active != Some(allowlist_is_active) {
                        if allowlist_is_active {
                            tracing::info!(target: "hsm_ttsr", "governed TTSR execution allowlist is active");
                        } else {
                            tracing::warn!(target: "hsm_ttsr", "governed TTSR worker is in recovery-only mode: no valid trainer allowlist; new execution claims are disabled");
                        }
                        allowlist_was_active = Some(allowlist_is_active);
                    }
                    match worker_tick(&pool, &worker_id, allowlist.as_ref()).await {
                        Ok(()) => crate::company_os::worker_supervisor::heartbeat("governed-ttsr"),
                        Err(error) => {
                            crate::company_os::worker_supervisor::tick_failed(
                                "governed-ttsr",
                                "governed_ttsr_tick_failed",
                            );
                            tracing::warn!(target: "hsm_ttsr", "governed TTSR tick failed: {error}");
                        }
                    }
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            }
        },
    ))
}
