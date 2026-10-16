//! Command execution ledger: the durable receipt and admission contract for
//! governed operational commands.
//!
//! This module owns the `hsm.company_os.command_execution_receipt.v1` document
//! and the Postgres writers behind it. The command runner composes these
//! functions; it does not own a second receipt or approval authority. Approval
//! evidence is read from, and consumed in, the existing
//! `company_approval_requests` ledger with the same one-shot semantics the
//! native-action doorbell uses.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

use crate::command_registry::{Authority, SideEffect, COMMAND_EXECUTION_RECEIPT_SCHEMA};

/// `company_approval_requests.action_type` for command-runner approvals.
pub const COMMAND_APPROVAL_ACTION_TYPE: &str = "command_operation";
/// `company_approval_requests.subject_type` for command-runner approvals.
pub const COMMAND_APPROVAL_SUBJECT_TYPE: &str = "command_execution";

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandStatus {
    Succeeded,
    Failed,
    TimedOut,
    Cancelled,
    ReconciliationRequired,
    Refused,
    Replayed,
}

impl CommandStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::TimedOut => "timed_out",
            Self::Cancelled => "cancelled",
            Self::ReconciliationRequired => "reconciliation_required",
            Self::Refused => "refused",
            Self::Replayed => "replayed",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CommandCost {
    pub amount_microunits: u64,
    pub unit: String,
}

/// One `hsm.company_os.command_execution_receipt.v1` document.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct CommandReceipt {
    pub schema: String,
    pub execution_id: Uuid,
    pub command_id: String,
    pub command_version: String,
    pub legacy_path: String,
    pub task_id: Option<Uuid>,
    pub run_id: Option<Uuid>,
    pub surface: String,
    pub authority: Authority,
    pub input_digest: String,
    pub idempotency_key_digest: Option<String>,
    /// The consumed `company_approval_requests.id` when the operation required
    /// an approval. Never populated from caller input; only from the ledger.
    pub approval_id: Option<Uuid>,
    pub started_at: DateTime<Utc>,
    pub duration_ms: u64,
    pub attempts: u32,
    pub status: CommandStatus,
    pub exit_status: Option<i32>,
    pub declared_side_effects: Vec<SideEffect>,
    pub observed_side_effects: Vec<SideEffect>,
    pub cost: Option<CommandCost>,
    pub result_digest: Option<String>,
    #[serde(default)]
    pub stdout_truncated: bool,
    #[serde(default)]
    pub stderr_truncated: bool,
    pub error: Option<String>,
}

/// What the ledger must settle before a typed target may run.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdmissionRequest {
    pub execution_id: Uuid,
    pub command_id: String,
    pub command_version: String,
    pub input_digest: String,
    pub company_id: Option<Uuid>,
    /// The acting principal as reported by the surface. Used only to make
    /// refusal stricter (an approver may not admit their own command).
    pub actor: Option<String>,
    /// Present when the operation is `keyed`: the claim is atomic.
    pub idempotency_key_digest: Option<String>,
    /// Present when the operation requires an approval. The reference points
    /// at a ledger row; the ledger decides whether it is authority.
    pub approval_reference: Option<Uuid>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApprovalEvidence {
    pub approval_id: Uuid,
    pub decided_by: String,
}

/// Outcome of one atomic admission.
#[derive(Clone, Debug, PartialEq)]
pub enum Admission {
    /// The claim (if any) is held by this execution and the approval (if any)
    /// is consumed. Execute exactly once.
    Execute { approval: Option<ApprovalEvidence> },
    /// A completed receipt already exists for this key and identical input.
    Replay(Box<CommandReceipt>),
    /// The key is held by an execution that never recorded a durable result.
    Reconcile { execution_id: Uuid, reason: String },
    /// Policy or evidence refused the execution before it started.
    Refuse(String),
}

/// Settle idempotency and approval in one transaction.
///
/// Order matters: the approval row is locked first so two concurrent callers
/// cannot both consume it, the claim is inserted second, and the approval is
/// marked `consumed` only when this execution will actually run. Replays and
/// reconciliation outcomes roll the transaction back without consuming.
pub async fn admit_command_execution(
    pool: &PgPool,
    request: &AdmissionRequest,
) -> Result<Admission, sqlx::Error> {
    let mut tx = pool.begin().await?;

    // Claim the key before looking at approval evidence. A retry of an
    // already-completed approved command carries the same approval reference,
    // but that one-shot approval is intentionally `consumed` now. Replays do
    // not execute and therefore must not require (or consume) a second grant.
    // The claim scope check below also prevents a replay from crossing tenant
    // boundaries.
    if let Some(key_digest) = request.idempotency_key_digest.as_deref() {
        let inserted = sqlx::query(
            r#"INSERT INTO company_command_execution_claims
                   (command_id, command_version, idempotency_key_digest, input_digest,
                    execution_id, company_id)
               VALUES ($1, $2, $3, $4, $5, $6)
               ON CONFLICT DO NOTHING"#,
        )
        .bind(&request.command_id)
        .bind(&request.command_version)
        .bind(key_digest)
        .bind(&request.input_digest)
        .bind(request.execution_id)
        .bind(request.company_id)
        .execute(&mut *tx)
        .await?
        .rows_affected();

        if inserted == 0 {
            let existing = sqlx::query(
                r#"SELECT execution_id, input_digest
                   FROM company_command_execution_claims
                   WHERE command_id=$1 AND command_version=$2
                     AND idempotency_key_digest=$3
                     AND company_id IS NOT DISTINCT FROM $4"#,
            )
            .bind(&request.command_id)
            .bind(&request.command_version)
            .bind(key_digest)
            .bind(request.company_id)
            .fetch_one(&mut *tx)
            .await?;
            let holder: Uuid = existing.get("execution_id");
            let held_input: String = existing.get("input_digest");
            let receipt = if held_input == request.input_digest {
                load_receipt(&mut tx, holder).await?
            } else {
                None
            };
            tx.rollback().await?;
            return Ok(settle_held_claim(request, holder, &held_input, receipt));
        }
    }

    // Approval is checked only for a new execution. If this succeeds but the
    // command later fails to record its receipt, the claim remains the durable
    // signal that reconciliation is required.
    let approval = match request.approval_reference {
        None => None,
        Some(approval_id) => match lock_live_approval(&mut tx, request, approval_id).await? {
            Ok(evidence) => Some(evidence),
            Err(reason) => {
                tx.rollback().await?;
                return Ok(Admission::Refuse(reason));
            }
        },
    };

    if let Some(evidence) = &approval {
        let company_id = request
            .company_id
            .expect("lock_live_approval requires a company id");
        sqlx::query(
            r#"UPDATE company_approval_requests
               SET status='consumed', consumed_at=clock_timestamp(),
                   consumed_receipt_id=$3, updated_at=clock_timestamp()
               WHERE company_id=$1 AND id=$2 AND status='approved'"#,
        )
        .bind(company_id)
        .bind(evidence.approval_id)
        .bind(request.execution_id)
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;
    Ok(Admission::Execute { approval })
}

/// Decide what a held idempotency claim means for a new request. Shared by the
/// Postgres ledger here and the in-process/file ledgers in the runner.
pub fn settle_held_claim(
    request: &AdmissionRequest,
    holder: Uuid,
    held_input: &str,
    receipt: Option<CommandReceipt>,
) -> Admission {
    if held_input != request.input_digest {
        return Admission::Refuse(format!(
            "idempotency key is already bound to different inputs by execution {holder}"
        ));
    }
    match receipt {
        Some(receipt) if receipt.status == CommandStatus::Succeeded => {
            Admission::Replay(Box::new(receipt))
        }
        Some(receipt) => Admission::Reconcile {
            execution_id: holder,
            reason: format!(
                "prior execution {holder} holds this idempotency key and ended {}",
                receipt.status.as_str()
            ),
        },
        None => Admission::Reconcile {
            execution_id: holder,
            reason: format!(
                "prior execution {holder} holds this idempotency key without a durable receipt"
            ),
        },
    }
}

async fn lock_live_approval(
    tx: &mut Transaction<'_, Postgres>,
    request: &AdmissionRequest,
    approval_id: Uuid,
) -> Result<Result<ApprovalEvidence, String>, sqlx::Error> {
    let Some(company_id) = request.company_id else {
        return Ok(Err(
            "approval verification requires a company id; none was supplied".to_owned(),
        ));
    };
    let row = sqlx::query(
        r#"SELECT decided_by
           FROM company_approval_requests
           WHERE company_id=$1 AND id=$2
             AND action_type=$3 AND subject_type=$4 AND subject_id=$5
             AND status='approved' AND decided_by IS NOT NULL
             AND (expires_at IS NULL OR expires_at > clock_timestamp())
           FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(approval_id)
    .bind(COMMAND_APPROVAL_ACTION_TYPE)
    .bind(COMMAND_APPROVAL_SUBJECT_TYPE)
    .bind(&request.input_digest)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(row) = row else {
        return Ok(Err(format!(
            "approval {approval_id} is not a live approved {COMMAND_APPROVAL_ACTION_TYPE} grant for this exact command input"
        )));
    };
    let decided_by: String = row.get("decided_by");
    // Separation of duties needs to know who is acting: without an actor the
    // approver could be the caller itself, so the approval is not live.
    let Some(actor) = request
        .actor
        .as_deref()
        .filter(|actor| !actor.trim().is_empty())
    else {
        return Ok(Err(format!(
            "approval {approval_id} requires an acting principal so a separate approver can be verified"
        )));
    };
    if decided_by.trim().eq_ignore_ascii_case(actor.trim()) {
        return Ok(Err(format!(
            "approval {approval_id} was decided by the acting principal; a separate approver is required"
        )));
    }
    Ok(Ok(ApprovalEvidence {
        approval_id,
        decided_by,
    }))
}

async fn load_receipt(
    tx: &mut Transaction<'_, Postgres>,
    execution_id: Uuid,
) -> Result<Option<CommandReceipt>, sqlx::Error> {
    let row =
        sqlx::query("SELECT receipt FROM company_command_execution_receipts WHERE execution_id=$1")
            .bind(execution_id)
            .fetch_optional(&mut **tx)
            .await?;
    match row {
        None => Ok(None),
        Some(row) => {
            let document: serde_json::Value = row.get("receipt");
            serde_json::from_value(document)
                .map(Some)
                .map_err(|error| sqlx::Error::Decode(Box::new(error)))
        }
    }
}

/// Append one receipt. The row is immutable once written.
pub async fn record_command_receipt(
    pool: &PgPool,
    receipt: &CommandReceipt,
    company_id: Option<Uuid>,
) -> Result<(), sqlx::Error> {
    if receipt.schema != COMMAND_EXECUTION_RECEIPT_SCHEMA {
        return Err(sqlx::Error::Protocol(format!(
            "refusing to record receipt with schema {:?}",
            receipt.schema
        )));
    }
    let document =
        serde_json::to_value(receipt).map_err(|error| sqlx::Error::Encode(Box::new(error)))?;
    sqlx::query(
        r#"INSERT INTO company_command_execution_receipts
               (execution_id, company_id, command_id, command_version, legacy_path,
                task_id, run_id, surface, authority, input_digest, idempotency_key_digest,
                approval_id, started_at, duration_ms, attempts, status, exit_status,
                result_digest, error, receipt)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16,
                   $17, $18, $19, $20)"#,
    )
    .bind(receipt.execution_id)
    .bind(company_id)
    .bind(&receipt.command_id)
    .bind(&receipt.command_version)
    .bind(&receipt.legacy_path)
    .bind(receipt.task_id)
    .bind(receipt.run_id)
    .bind(&receipt.surface)
    .bind(authority_label(receipt.authority))
    .bind(&receipt.input_digest)
    .bind(receipt.idempotency_key_digest.as_deref())
    .bind(receipt.approval_id)
    .bind(receipt.started_at)
    .bind(i64::try_from(receipt.duration_ms).unwrap_or(i64::MAX))
    .bind(i32::try_from(receipt.attempts).unwrap_or(i32::MAX))
    .bind(receipt.status.as_str())
    .bind(receipt.exit_status)
    .bind(receipt.result_digest.as_deref())
    .bind(receipt.error.as_deref())
    .bind(document)
    .execute(pool)
    .await?;
    Ok(())
}

fn authority_label(authority: Authority) -> &'static str {
    match authority {
        Authority::ReadOnly => "read-only",
        Authority::LocalWorkspaceWrite => "local-workspace-write",
        Authority::LedgerMutation => "ledger-mutation",
        Authority::ExternalSideEffect => "external-side-effect",
        Authority::PrivilegedRuntime => "privileged-runtime",
        Authority::Delegated => "delegated",
        Authority::NotApplicable => "not-applicable",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command_registry::Authority;

    const APPROVALS_MIGRATION: &str = include_str!(
        "../../../migrations/20260417100000__company_autonomy_scheduler_approval_kpi.sql"
    );
    const DOORBELL_MIGRATION: &str =
        include_str!("../../../migrations/20260827160000__native_action_approval_doorbell.sql");
    const LEDGER_MIGRATION: &str =
        include_str!("../../../migrations/20260904010000__company_command_execution_ledger.sql");
    const CLAIM_SCOPE_MIGRATION: &str = include_str!(
        "../../../migrations/20260904050000__company_command_execution_claim_scope.sql"
    );

    fn digest(seed: &str) -> String {
        use sha2::{Digest, Sha256};
        format!("sha256:{:x}", Sha256::digest(seed.as_bytes()))
    }

    fn receipt(
        execution_id: Uuid,
        key: &str,
        input: &str,
        status: CommandStatus,
    ) -> CommandReceipt {
        CommandReceipt {
            schema: COMMAND_EXECUTION_RECEIPT_SCHEMA.into(),
            execution_id,
            command_id: "company_os.test.deploy".into(),
            command_version: "1.0.0".into(),
            legacy_path: "scripts/test".into(),
            task_id: None,
            run_id: None,
            surface: "test".into(),
            authority: Authority::ExternalSideEffect,
            input_digest: digest(input),
            idempotency_key_digest: Some(digest(key)),
            approval_id: None,
            started_at: Utc::now(),
            duration_ms: 3,
            attempts: 1,
            status,
            exit_status: Some(0),
            declared_side_effects: vec![SideEffect::ExternalSystem],
            observed_side_effects: Vec::new(),
            cost: None,
            result_digest: Some(digest("result")),
            stdout_truncated: false,
            stderr_truncated: false,
            error: None,
        }
    }

    fn request(execution_id: Uuid, key: &str, input: &str) -> AdmissionRequest {
        AdmissionRequest {
            execution_id,
            command_id: "company_os.test.deploy".into(),
            command_version: "1.0.0".into(),
            input_digest: digest(input),
            company_id: None,
            actor: Some("operator".into()),
            idempotency_key_digest: Some(digest(key)),
            approval_reference: None,
        }
    }

    async fn install(pool: &PgPool) -> Uuid {
        sqlx::raw_sql(
            r#"CREATE TABLE companies(id UUID PRIMARY KEY DEFAULT gen_random_uuid());
               CREATE TABLE company_connectors(id UUID PRIMARY KEY DEFAULT gen_random_uuid());"#,
        )
        .execute(pool)
        .await
        .expect("install prerequisites");
        // The approvals migration also creates unrelated scheduler tables; only
        // the approvals ledger is needed here, so failures on other statements
        // that depend on absent tables are tolerated by executing statement by
        // statement.
        for statement in APPROVALS_MIGRATION.split(";\n") {
            let statement = statement.trim();
            if statement.is_empty() || !statement.contains("company_approval_requests") {
                continue;
            }
            sqlx::raw_sql(statement)
                .execute(pool)
                .await
                .expect("install approvals ledger statement");
        }
        sqlx::raw_sql(DOORBELL_MIGRATION)
            .execute(pool)
            .await
            .expect("install approval doorbell columns");
        sqlx::raw_sql(LEDGER_MIGRATION)
            .execute(pool)
            .await
            .expect("install command execution ledger");
        sqlx::raw_sql(CLAIM_SCOPE_MIGRATION)
            .execute(pool)
            .await
            .expect("install tenant-scoped command claims");
        sqlx::query_scalar("INSERT INTO companies DEFAULT VALUES RETURNING id")
            .fetch_one(pool)
            .await
            .expect("seed company")
    }

    async fn approve(pool: &PgPool, company_id: Uuid, input: &str, decided_by: &str) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO company_approval_requests
                   (company_id, risk_domain, risk_level, action_type, subject_type, subject_id,
                    status, requested_by, decided_by, decided_at)
               VALUES ($1, 'commands', 'high', $2, $3, $4, 'approved', 'operator', $5, now())
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(COMMAND_APPROVAL_ACTION_TYPE)
        .bind(COMMAND_APPROVAL_SUBJECT_TYPE)
        .bind(digest(input))
        .bind(decided_by)
        .fetch_one(pool)
        .await
        .expect("seed approval")
    }

    #[sqlx::test]
    async fn an_approval_without_an_acting_principal_is_refused_and_kept(pool: PgPool) {
        let company_id = install(&pool).await;
        let approval_id = approve(&pool, company_id, "deploy-input", "reviewer").await;

        for actor in [None, Some("  ".to_owned())] {
            let mut anonymous = request(Uuid::new_v4(), "key-anon", "deploy-input");
            anonymous.idempotency_key_digest = None;
            anonymous.company_id = Some(company_id);
            anonymous.approval_reference = Some(approval_id);
            anonymous.actor = actor.clone();
            let refused = admit_command_execution(&pool, &anonymous)
                .await
                .expect("actor-less admission");
            assert!(
                matches!(&refused, Admission::Refuse(reason) if reason.contains("acting principal")),
                "actor {actor:?}: got {refused:?}"
            );
        }
        let status: String =
            sqlx::query_scalar("SELECT status FROM company_approval_requests WHERE id=$1")
                .bind(approval_id)
                .fetch_one(&pool)
                .await
                .expect("load approval");
        assert_eq!(
            status, "approved",
            "a refused admission leaves the approval live"
        );
    }

    #[sqlx::test]
    async fn keyed_claim_is_taken_once_and_replays_only_a_succeeded_receipt(pool: PgPool) {
        install(&pool).await;
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();

        let admission = admit_command_execution(&pool, &request(first, "key-1", "input-a"))
            .await
            .expect("first admission");
        assert_eq!(admission, Admission::Execute { approval: None });

        let held = admit_command_execution(&pool, &request(second, "key-1", "input-a"))
            .await
            .expect("second admission");
        assert!(
            matches!(&held, Admission::Reconcile { execution_id, .. } if *execution_id == first),
            "a held claim without a receipt must require reconciliation, got {held:?}"
        );

        record_command_receipt(
            &pool,
            &receipt(first, "key-1", "input-a", CommandStatus::Succeeded),
            None,
        )
        .await
        .expect("record receipt");

        let replayed = admit_command_execution(&pool, &request(second, "key-1", "input-a"))
            .await
            .expect("replay admission");
        assert!(
            matches!(&replayed, Admission::Replay(receipt) if receipt.execution_id == first),
            "same key and input must replay, got {replayed:?}"
        );

        let rebound = admit_command_execution(&pool, &request(second, "key-1", "input-b"))
            .await
            .expect("rebound admission");
        assert!(
            matches!(&rebound, Admission::Refuse(reason) if reason.contains("different inputs")),
            "same key with different input must be refused, got {rebound:?}"
        );
    }

    #[sqlx::test]
    async fn failed_holder_requires_reconciliation_not_replay(pool: PgPool) {
        install(&pool).await;
        let first = Uuid::new_v4();
        admit_command_execution(&pool, &request(first, "key-2", "input"))
            .await
            .expect("claim");
        record_command_receipt(
            &pool,
            &receipt(first, "key-2", "input", CommandStatus::Failed),
            None,
        )
        .await
        .expect("record failed receipt");

        let again = admit_command_execution(&pool, &request(Uuid::new_v4(), "key-2", "input"))
            .await
            .expect("second admission");
        assert!(
            matches!(&again, Admission::Reconcile { reason, .. } if reason.contains("ended failed")),
            "got {again:?}"
        );
    }

    #[sqlx::test]
    async fn approved_keyed_retry_replays_without_requiring_a_second_approval(pool: PgPool) {
        let company_id = install(&pool).await;
        let approval_id = approve(&pool, company_id, "deploy-input", "reviewer").await;

        let first = Uuid::new_v4();
        let mut admitted = request(first, "key-approved", "deploy-input");
        admitted.company_id = Some(company_id);
        admitted.approval_reference = Some(approval_id);
        assert!(matches!(
            admit_command_execution(&pool, &admitted).await.expect("first admission"),
            Admission::Execute { approval: Some(ApprovalEvidence { approval_id: id, .. }) }
                if id == approval_id
        ));
        record_command_receipt(
            &pool,
            &receipt(
                first,
                "key-approved",
                "deploy-input",
                CommandStatus::Succeeded,
            ),
            Some(company_id),
        )
        .await
        .expect("record approved receipt");

        let mut retry = admitted;
        retry.execution_id = Uuid::new_v4();
        let replayed = admit_command_execution(&pool, &retry)
            .await
            .expect("approved keyed retry");
        assert!(
            matches!(&replayed, Admission::Replay(previous) if previous.execution_id == first),
            "a completed approved keyed command must replay, got {replayed:?}"
        );
    }

    #[sqlx::test]
    async fn keyed_claims_are_independent_between_companies(pool: PgPool) {
        let first_company = install(&pool).await;
        let second_company: Uuid =
            sqlx::query_scalar("INSERT INTO companies DEFAULT VALUES RETURNING id")
                .fetch_one(&pool)
                .await
                .expect("seed second company");

        let first = Uuid::new_v4();
        let mut first_request = request(first, "same-key", "same-input");
        first_request.company_id = Some(first_company);
        assert_eq!(
            admit_command_execution(&pool, &first_request)
                .await
                .expect("first company admission"),
            Admission::Execute { approval: None }
        );
        record_command_receipt(
            &pool,
            &receipt(first, "same-key", "same-input", CommandStatus::Succeeded),
            Some(first_company),
        )
        .await
        .expect("record first company receipt");

        let second = Uuid::new_v4();
        let mut second_request = request(second, "same-key", "same-input");
        second_request.company_id = Some(second_company);
        assert_eq!(
            admit_command_execution(&pool, &second_request)
                .await
                .expect("second company admission"),
            Admission::Execute { approval: None }
        );
    }

    #[sqlx::test]
    async fn approval_is_verified_against_the_ledger_and_consumed_once(pool: PgPool) {
        let company_id = install(&pool).await;
        let approval_id = approve(&pool, company_id, "deploy-input", "reviewer").await;

        let mut unbound = request(Uuid::new_v4(), "key-3", "deploy-input");
        unbound.idempotency_key_digest = None;
        unbound.approval_reference = Some(approval_id);
        let refused = admit_command_execution(&pool, &unbound)
            .await
            .expect("admission without company");
        assert!(
            matches!(&refused, Admission::Refuse(reason) if reason.contains("company id")),
            "got {refused:?}"
        );

        let mut wrong_input = unbound.clone();
        wrong_input.company_id = Some(company_id);
        wrong_input.input_digest = digest("other-input");
        let refused = admit_command_execution(&pool, &wrong_input)
            .await
            .expect("admission with wrong input");
        assert!(
            matches!(&refused, Admission::Refuse(reason) if reason.contains("exact command input")),
            "got {refused:?}"
        );

        let mut self_approved = unbound.clone();
        self_approved.company_id = Some(company_id);
        self_approved.actor = Some("Reviewer".into());
        let refused = admit_command_execution(&pool, &self_approved)
            .await
            .expect("self-approval admission");
        assert!(
            matches!(&refused, Admission::Refuse(reason) if reason.contains("separate approver")),
            "got {refused:?}"
        );

        let mut admitted = unbound.clone();
        admitted.company_id = Some(company_id);
        let execution = admit_command_execution(&pool, &admitted)
            .await
            .expect("admission");
        assert_eq!(
            execution,
            Admission::Execute {
                approval: Some(ApprovalEvidence {
                    approval_id,
                    decided_by: "reviewer".into(),
                }),
            }
        );

        let status: String =
            sqlx::query_scalar("SELECT status FROM company_approval_requests WHERE id=$1")
                .bind(approval_id)
                .fetch_one(&pool)
                .await
                .expect("approval status");
        assert_eq!(status, "consumed");

        let mut replayed_request = admitted.clone();
        replayed_request.execution_id = Uuid::new_v4();
        let refused = admit_command_execution(&pool, &replayed_request)
            .await
            .expect("second consumption");
        assert!(
            matches!(&refused, Admission::Refuse(_)),
            "a consumed approval must never admit twice, got {refused:?}"
        );
    }

    #[sqlx::test]
    async fn receipts_are_append_only_and_bound_to_their_document(pool: PgPool) {
        install(&pool).await;
        let execution_id = Uuid::new_v4();
        let document = receipt(execution_id, "key-4", "input", CommandStatus::Succeeded);
        record_command_receipt(&pool, &document, None)
            .await
            .expect("record");

        let duplicate = record_command_receipt(&pool, &document, None).await;
        assert!(duplicate.is_err(), "execution ids are unique");

        let update = sqlx::query(
            "UPDATE company_command_execution_receipts SET status='failed' WHERE execution_id=$1",
        )
        .bind(execution_id)
        .execute(&pool)
        .await;
        assert!(update.is_err(), "receipts must be append-only");

        let delete =
            sqlx::query("DELETE FROM company_command_execution_receipts WHERE execution_id=$1")
                .bind(execution_id)
                .execute(&pool)
                .await;
        assert!(delete.is_err(), "receipts must be append-only");

        let mut wrong_schema = document.clone();
        wrong_schema.execution_id = Uuid::new_v4();
        wrong_schema.schema = "other".into();
        assert!(record_command_receipt(&pool, &wrong_schema, None)
            .await
            .is_err());
    }
}
