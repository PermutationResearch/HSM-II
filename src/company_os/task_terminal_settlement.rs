//! Canonical Company OS task-terminal settlement.
//!
//! A Beads-linked task is not complete merely because a runtime finished. The
//! external work authority must first have a definitive, receipt-backed close
//! for every exact link. These helpers acquire the Company OS task row before
//! reading outbox state, matching the repository-wide task-first lock order.
//!
//! The database trigger installed with this module is the universal safety net.
//! Runtime writers should additionally pass their expected run id here so close
//! evidence from another successful run cannot settle their transition.

use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{FromRow, Postgres, Transaction};
use uuid::Uuid;

use super::work_package_governance::{redact_secret_text, redact_value, with_governance};

const BREAK_GLASS_SCHEMA: &str = "company_os.linked_terminal_break_glass.v1";
const BREAK_GLASS_ACTION: &str = "authored_linked_terminal_break_glass";
const MAX_BREAK_GLASS_REASON_CHARS: usize = 500;
const MAX_BREAK_GLASS_ACTOR_CHARS: usize = 200;
const MAX_IDEMPOTENCY_KEY_CHARS: usize = 256;
const MAX_LINKED_BEADS: usize = 128;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TerminalTaskState {
    Done,
    Closed,
}

impl TerminalTaskState {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::Closed => "closed",
        }
    }
}

#[derive(Clone, Debug, FromRow, Serialize)]
pub(crate) struct TerminalLinkEvidence {
    pub(crate) bead_id: String,
    pub(crate) close_operation_id: Option<Uuid>,
    pub(crate) close_run_id: Option<Uuid>,
    pub(crate) ledger_sequence: Option<i64>,
    pub(crate) operation_status: Option<String>,
    pub(crate) observation_classification: Option<String>,
    pub(crate) external_status: Option<String>,
    pub(crate) gate_evidence_digest: Option<String>,
    pub(crate) settlement_event_kind: Option<String>,
    pub(crate) exact_completion: bool,
    pub(crate) violation: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum TerminalSettlementRefusal {
    NotFound,
    AlreadyTerminal,
    ExternalCloseUnsettled,
    ClosePendingRequired,
}

impl TerminalSettlementRefusal {
    pub(crate) fn code(&self) -> &'static str {
        match self {
            Self::NotFound => "task_not_found",
            Self::AlreadyTerminal => "task_already_terminal",
            Self::ExternalCloseUnsettled => "external_close_unsettled",
            Self::ClosePendingRequired => "task_close_pending_required",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct TerminalSettlementProof {
    pub(crate) previous_state: String,
    pub(crate) expected_run_id: Option<Uuid>,
    pub(crate) links: Vec<TerminalLinkEvidence>,
}

impl TerminalSettlementProof {
    pub(crate) fn linked_beads(&self) -> usize {
        self.links.len()
    }
}

/// Stage the operator-facing run snapshot under the same task-first terminal
/// transaction as the authoritative run. An absent snapshot is valid for
/// execution lanes that never create one; any present snapshot must match the
/// exact run and dispatch generation or terminal staging fails closed.
pub(crate) async fn stage_settlement_pending_snapshot_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
    dispatch_generation: Option<Uuid>,
) -> Result<(), sqlx::Error> {
    let updated = sqlx::query(
        r#"UPDATE task_run_snapshots
           SET run_status='settlement_pending', finished_at=NULL, updated_at=NOW()
           WHERE company_id=$1 AND task_id=$2 AND run_id=$3
             AND dispatch_generation IS NOT DISTINCT FROM $4
             AND run_status='running'"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(run_id)
    .bind(dispatch_generation)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    if updated == 1 {
        return Ok(());
    }
    let snapshot_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM task_run_snapshots WHERE company_id=$1 AND task_id=$2)",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&mut **tx)
    .await?;
    if snapshot_exists {
        return Err(sqlx::Error::Protocol(
            "terminal staging requires the exact running task snapshot".into(),
        ));
    }
    Ok(())
}

async fn lock_task_state_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        r#"SELECT state
           FROM tasks
           WHERE company_id=$1 AND id=$2
           FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_optional(&mut **tx)
    .await
}

async fn terminal_link_evidence_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    expected_run_id: Option<Uuid>,
) -> Result<Vec<TerminalLinkEvidence>, sqlx::Error> {
    sqlx::query_as::<_, TerminalLinkEvidence>(
        r#"SELECT *
           FROM company_task_terminal_settlement_evidence($1,$2,$3)"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(expected_run_id)
    .fetch_all(&mut **tx)
    .await
}

/// Exact terminal-worker replay may arrive after the external close has
/// already promoted the task. Re-attest every linked bead against that run so
/// the replay can be acknowledged without reopening or duplicating receipts.
pub(crate) async fn terminal_replay_is_acknowledged_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
) -> Result<bool, sqlx::Error> {
    let task_is_terminal: bool = sqlx::query_scalar(
        r#"SELECT EXISTS(
               SELECT 1
               FROM tasks task
               JOIN agent_runs run
                 ON run.company_id=task.company_id
                AND run.task_id=task.id
                AND run.id=task.terminal_run_id
               WHERE task.company_id=$1 AND task.id=$2
                 AND task.state IN ('done','closed')
                 AND task.terminal_run_id=$3
                 AND run.status='success' AND run.finished_at IS NOT NULL
                 AND NOT EXISTS (
                     SELECT 1 FROM task_run_snapshots snapshot
                     WHERE snapshot.company_id=task.company_id
                       AND snapshot.task_id=task.id
                       AND (
                           snapshot.run_id IS DISTINCT FROM run.id
                           OR snapshot.run_status<>'success'
                           OR snapshot.finished_at IS NULL
                       )
                 )
           )"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(run_id)
    .fetch_one(&mut **tx)
    .await?;
    let links = terminal_link_evidence_tx(tx, company_id, task_id, Some(run_id)).await?;
    if task_is_terminal && !links.is_empty() && links.iter().all(|link| link.violation.is_none()) {
        return Ok(true);
    }
    sqlx::query_scalar(
        r#"SELECT EXISTS(
               SELECT 1
               FROM company_task_terminal_break_glass break_glass
               JOIN tasks task
                 ON task.company_id=break_glass.company_id
                AND task.id=break_glass.task_id
               JOIN agent_runs run
                 ON run.company_id=task.company_id
                AND run.task_id=task.id
                AND run.id=task.terminal_run_id
               JOIN governance_events receipt
                 ON receipt.company_id=break_glass.company_id
                AND receipt.id=break_glass.receipt_id
               WHERE break_glass.company_id=$1
                 AND break_glass.task_id=$2
                 AND task.state IN ('done','closed')
                 AND task.terminal_run_id=$3
                 AND run.status='success' AND run.finished_at IS NOT NULL
                 AND (break_glass.expected_run_id=$3 OR break_glass.expected_run_id IS NULL)
                 AND break_glass.terminal_generation=task.terminal_generation
                 AND receipt.action=$4
                 AND receipt.origin='system'
                 AND receipt.subject_type='task'
                 AND receipt.subject_id=$2::text
                 AND receipt.payload->>'request_hash'=break_glass.request_hash
           )"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(run_id)
    .bind(BREAK_GLASS_ACTION)
    .fetch_one(&mut **tx)
    .await
}

async fn validate_locked_task_terminal_settlement_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    previous_state: String,
    expected_run_id: Option<Uuid>,
) -> Result<Result<TerminalSettlementProof, TerminalSettlementRefusal>, sqlx::Error> {
    if matches!(previous_state.as_str(), "done" | "closed") {
        return Ok(Err(TerminalSettlementRefusal::AlreadyTerminal));
    }
    let links = terminal_link_evidence_tx(tx, company_id, task_id, expected_run_id).await?;
    if links.iter().any(|link| link.violation.is_some()) {
        return Ok(Err(TerminalSettlementRefusal::ExternalCloseUnsettled));
    }
    if expected_run_id.is_some() && !links.is_empty() && previous_state != "close_pending" {
        return Ok(Err(TerminalSettlementRefusal::ClosePendingRequired));
    }
    Ok(Ok(TerminalSettlementProof {
        previous_state,
        expected_run_id,
        links,
    }))
}

/// Lock the exact Company OS task first, then validate every linked Bead's
/// causally latest close. No links is a valid proof: ordinary unlinked tasks
/// retain their existing terminal behavior.
pub(crate) async fn validate_task_terminal_settlement_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    expected_run_id: Option<Uuid>,
) -> Result<Result<TerminalSettlementProof, TerminalSettlementRefusal>, sqlx::Error> {
    let Some(previous_state) = lock_task_state_tx(tx, company_id, task_id).await? else {
        return Ok(Err(TerminalSettlementRefusal::NotFound));
    };
    validate_locked_task_terminal_settlement_tx(
        tx,
        company_id,
        task_id,
        previous_state,
        expected_run_id,
    )
    .await
}

/// Validate and perform one ordinary nonterminal -> done/closed transition in
/// the caller-owned transaction. The database trigger independently rechecks
/// the durable evidence on UPDATE.
pub(crate) async fn settle_task_terminal_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    target_state: TerminalTaskState,
    expected_run_id: Option<Uuid>,
) -> Result<Result<TerminalSettlementProof, TerminalSettlementRefusal>, sqlx::Error> {
    let proof = match validate_task_terminal_settlement_tx(tx, company_id, task_id, expected_run_id)
        .await?
    {
        Ok(proof) => proof,
        Err(refusal) => return Ok(Err(refusal)),
    };
    let updated = sqlx::query(
        r#"UPDATE tasks
           SET state=$1, updated_at=now()
           WHERE company_id=$2 AND id=$3 AND state=$4"#,
    )
    .bind(target_state.as_str())
    .bind(company_id)
    .bind(task_id)
    .bind(&proof.previous_state)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    if updated != 1 {
        return Ok(Err(TerminalSettlementRefusal::NotFound));
    }
    if let Some(run_id) = expected_run_id {
        super::agent_runs::feedback_learning::derive_for_published_run_tx(tx, company_id, run_id)
            .await?;
    }
    Ok(Ok(proof))
}

#[derive(Clone, Debug)]
pub(crate) struct TerminalBreakGlassRequest<'a> {
    pub(crate) company_id: Uuid,
    pub(crate) task_id: Uuid,
    pub(crate) target_state: TerminalTaskState,
    pub(crate) expected_run_id: Option<Uuid>,
    pub(crate) actor: &'a str,
    pub(crate) reason: &'a str,
    pub(crate) idempotency_key: &'a str,
    /// Server-produced governance context from a resolved principal token.
    pub(crate) governance: &'a Value,
}

#[derive(Clone, Debug, FromRow, Serialize)]
pub(crate) struct TerminalBreakGlassEvidence {
    pub(crate) id: Uuid,
    pub(crate) company_id: Uuid,
    pub(crate) task_id: Uuid,
    pub(crate) from_state: String,
    pub(crate) to_state: String,
    pub(crate) expected_run_id: Option<Uuid>,
    pub(crate) terminal_generation: i64,
    pub(crate) reason: String,
    pub(crate) actor: String,
    pub(crate) idempotency_key: String,
    pub(crate) request_hash: String,
    pub(crate) residual_inconsistency: Value,
    pub(crate) receipt_id: Uuid,
}

#[derive(Clone, Debug)]
pub(crate) struct TerminalBreakGlassOutcome {
    pub(crate) evidence: TerminalBreakGlassEvidence,
    pub(crate) created: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum TerminalBreakGlassRefusal {
    InvalidRequest,
    AuthorityRequired,
    NotFound,
    AlreadyTerminal,
    UnlinkedTask,
    SettlementAlreadySatisfied,
    ClosePendingRequired,
    WrongRun,
    TooManyLinkedBeads,
    IdempotencyMismatch,
    StaleReplay,
}

impl TerminalBreakGlassRefusal {
    pub(crate) fn code(&self) -> &'static str {
        match self {
            Self::InvalidRequest => "break_glass_invalid_request",
            Self::AuthorityRequired => "break_glass_owner_admin_required",
            Self::NotFound => "task_not_found",
            Self::AlreadyTerminal => "task_already_terminal",
            Self::UnlinkedTask => "break_glass_unlinked_task",
            Self::SettlementAlreadySatisfied => "break_glass_settlement_already_satisfied",
            Self::ClosePendingRequired => "break_glass_close_pending_required",
            Self::WrongRun => "break_glass_wrong_terminal_run",
            Self::TooManyLinkedBeads => "break_glass_link_bound_exceeded",
            Self::IdempotencyMismatch => "break_glass_idempotency_mismatch",
            Self::StaleReplay => "break_glass_stale_replay",
        }
    }
}

fn bounded_nonempty(value: &str, max_chars: usize) -> Option<&str> {
    let trimmed = value.trim();
    (!trimmed.is_empty() && trimmed.chars().count() <= max_chars).then_some(trimmed)
}

fn break_glass_request_hash(
    request: &TerminalBreakGlassRequest<'_>,
    terminal_generation: i64,
) -> String {
    let body = json!({
        "schema": BREAK_GLASS_SCHEMA,
        "company_id": request.company_id,
        "task_id": request.task_id,
        "to_state": request.target_state.as_str(),
        "expected_run_id": request.expected_run_id,
        "terminal_generation": terminal_generation,
        "actor": request.actor.trim(),
        "reason": request.reason.trim(),
    });
    format!("{:x}", Sha256::digest(body.to_string().as_bytes()))
}

async fn actor_has_break_glass_authority_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    governance: &Value,
) -> Result<bool, sqlx::Error> {
    let token_id = governance
        .get("principal_token_id")
        .and_then(Value::as_str)
        .and_then(|value| Uuid::parse_str(value).ok());
    if governance.get("auth_mode").and_then(Value::as_str) != Some("principal_token")
        || governance
            .get("authenticated_principal")
            .and_then(Value::as_str)
            != Some(actor)
        || token_id.is_none()
    {
        return Ok(false);
    }
    sqlx::query_scalar(
        r#"SELECT EXISTS(
               SELECT 1
               FROM company_principal_tokens token
               JOIN company_agents agent
                 ON agent.company_id=token.company_id
                AND agent.id=token.principal_id
               WHERE token.company_id=$1
                 AND token.id=$3
                 AND token.principal=$2
                 AND token.principal_kind='company_agent'
                 AND token.status='active'
                 AND (token.expires_at IS NULL OR token.expires_at>now())
                 AND agent.name=$2
                 AND agent.status='active'
                 AND lower(agent.role) IN ('owner','admin')
           )"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(token_id)
    .fetch_one(&mut **tx)
    .await
}

fn residual_json(links: &[TerminalLinkEvidence]) -> Value {
    Value::Array(
        links
            .iter()
            .filter_map(|link| {
                link.violation.as_ref().map(|violation| {
                    json!({
                        "bead_id": link.bead_id,
                        "violation": violation,
                        "close_operation_id": link.close_operation_id,
                        "close_run_id": link.close_run_id,
                        "ledger_sequence": link.ledger_sequence,
                    })
                })
            })
            .collect(),
    )
}

/// Record and consume an explicit linked-task terminal break-glass decision.
///
/// The HTTP endpoint resolves the caller's principal and builds the supplied
/// governance context before invoking this primitive. The primitive
/// independently requires that context to name an authenticated,
/// active owner/admin and commits receipt, append-only evidence, and task state
/// inside the caller's single task-first transaction.
pub(crate) async fn break_glass_task_terminal_tx(
    tx: &mut Transaction<'_, Postgres>,
    request: TerminalBreakGlassRequest<'_>,
) -> Result<Result<TerminalBreakGlassOutcome, TerminalBreakGlassRefusal>, sqlx::Error> {
    let Some(actor) = bounded_nonempty(request.actor, MAX_BREAK_GLASS_ACTOR_CHARS) else {
        return Ok(Err(TerminalBreakGlassRefusal::InvalidRequest));
    };
    let Some(reason) = bounded_nonempty(request.reason, MAX_BREAK_GLASS_REASON_CHARS) else {
        return Ok(Err(TerminalBreakGlassRefusal::InvalidRequest));
    };
    // Receipt payloads pass through the governance redaction sink. Persist the
    // same canonical representation in authority evidence so the database can
    // compare them exactly without retaining a pasted credential in either.
    let canonical_reason = redact_secret_text(reason);
    let Some(idempotency_key) =
        bounded_nonempty(request.idempotency_key, MAX_IDEMPOTENCY_KEY_CHARS)
    else {
        return Ok(Err(TerminalBreakGlassRefusal::InvalidRequest));
    };
    let Some((previous_state, current_terminal_run_id, terminal_generation)) =
        sqlx::query_as::<_, (String, Option<Uuid>, i64)>(
            r#"SELECT state,terminal_run_id,terminal_generation
               FROM tasks WHERE company_id=$1 AND id=$2 FOR UPDATE"#,
        )
        .bind(request.company_id)
        .bind(request.task_id)
        .fetch_optional(&mut **tx)
        .await?
    else {
        return Ok(Err(TerminalBreakGlassRefusal::NotFound));
    };
    let request_hash = break_glass_request_hash(&request, terminal_generation);

    // The task row remains the first lock. Serialize the company-local key only
    // after it so two tasks cannot race the unique idempotency row into a raw
    // constraint error.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1),hashtext($2))")
        .bind(request.company_id.to_string())
        .bind(format!("terminal_break_glass:{idempotency_key}"))
        .execute(&mut **tx)
        .await?;

    if !actor_has_break_glass_authority_tx(tx, request.company_id, actor, request.governance)
        .await?
    {
        return Ok(Err(TerminalBreakGlassRefusal::AuthorityRequired));
    }

    let existing = sqlx::query_as::<_, TerminalBreakGlassEvidence>(
        r#"SELECT id,company_id,task_id,from_state,to_state,expected_run_id,
                  terminal_generation,reason,actor,idempotency_key,request_hash,
                  residual_inconsistency,receipt_id
           FROM company_task_terminal_break_glass
           WHERE company_id=$1 AND idempotency_key=$2"#,
    )
    .bind(request.company_id)
    .bind(idempotency_key)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some(existing) = existing {
        if existing.request_hash != request_hash {
            return Ok(Err(TerminalBreakGlassRefusal::IdempotencyMismatch));
        }
        if previous_state != existing.to_state {
            return Ok(Err(TerminalBreakGlassRefusal::StaleReplay));
        }
        if terminal_generation != existing.terminal_generation
            || existing
                .expected_run_id
                .is_some_and(|run_id| current_terminal_run_id != Some(run_id))
        {
            return Ok(Err(TerminalBreakGlassRefusal::StaleReplay));
        }
        return Ok(Ok(TerminalBreakGlassOutcome {
            evidence: existing,
            created: false,
        }));
    }

    if matches!(previous_state.as_str(), "done" | "closed") {
        return Ok(Err(TerminalBreakGlassRefusal::AlreadyTerminal));
    }
    if previous_state != "close_pending" {
        return Ok(Err(TerminalBreakGlassRefusal::ClosePendingRequired));
    }
    let Some(current_terminal_run_id) = current_terminal_run_id else {
        return Ok(Err(TerminalBreakGlassRefusal::WrongRun));
    };
    if request.expected_run_id != Some(current_terminal_run_id) {
        return Ok(Err(TerminalBreakGlassRefusal::WrongRun));
    }
    let links = terminal_link_evidence_tx(
        tx,
        request.company_id,
        request.task_id,
        request.expected_run_id,
    )
    .await?;
    if links.is_empty() {
        return Ok(Err(TerminalBreakGlassRefusal::UnlinkedTask));
    }
    if links.len() > MAX_LINKED_BEADS {
        return Ok(Err(TerminalBreakGlassRefusal::TooManyLinkedBeads));
    }
    let residual_inconsistency = redact_value(&residual_json(&links));
    if residual_inconsistency
        .as_array()
        .is_none_or(|residual| residual.is_empty())
    {
        return Ok(Err(TerminalBreakGlassRefusal::SettlementAlreadySatisfied));
    }

    let receipt_payload = with_governance(
        json!({
            "schema": BREAK_GLASS_SCHEMA,
            "task_id": request.task_id,
            "from_state": previous_state,
            "to_state": request.target_state.as_str(),
            "expected_run_id": request.expected_run_id,
            "terminal_generation": terminal_generation,
            "reason": canonical_reason,
            "request_hash": request_hash,
            "residual_inconsistency": residual_inconsistency,
            "note": "Exceptional human authority completed a linked Company OS task without definitive external close settlement. The residual inconsistency remains explicit and requires reconciliation.",
        }),
        request.governance,
    );
    let receipt_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO governance_events(
               company_id,actor,action,subject_type,subject_id,payload,severity,origin
           ) VALUES($1,$2,$3,'task',$4,$5,'warn','system')
           RETURNING id"#,
    )
    .bind(request.company_id)
    .bind(actor)
    .bind(BREAK_GLASS_ACTION)
    .bind(request.task_id.to_string())
    .bind(sqlx::types::Json(receipt_payload))
    .fetch_one(&mut **tx)
    .await?;

    let evidence = sqlx::query_as::<_, TerminalBreakGlassEvidence>(
        r#"INSERT INTO company_task_terminal_break_glass(
               company_id,task_id,from_state,to_state,expected_run_id,terminal_generation,
               reason,actor,idempotency_key,request_hash,
               residual_inconsistency,receipt_id
           ) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)
           RETURNING id,company_id,task_id,from_state,to_state,expected_run_id,
                     terminal_generation,reason,actor,idempotency_key,request_hash,
                     residual_inconsistency,receipt_id"#,
    )
    .bind(request.company_id)
    .bind(request.task_id)
    .bind(&previous_state)
    .bind(request.target_state.as_str())
    .bind(request.expected_run_id)
    .bind(terminal_generation)
    .bind(&canonical_reason)
    .bind(actor)
    .bind(idempotency_key)
    .bind(&request_hash)
    .bind(sqlx::types::Json(residual_inconsistency))
    .bind(receipt_id)
    .fetch_one(&mut **tx)
    .await?;

    let updated = sqlx::query(
        r#"UPDATE tasks
           SET state=$1, updated_at=now()
           WHERE company_id=$2 AND id=$3 AND state=$4"#,
    )
    .bind(request.target_state.as_str())
    .bind(request.company_id)
    .bind(request.task_id)
    .bind(&previous_state)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    if updated != 1 {
        return Ok(Err(TerminalBreakGlassRefusal::StaleReplay));
    }
    if let Some(run_id) = request.expected_run_id {
        super::agent_runs::feedback_learning::derive_for_published_run_tx(
            tx,
            request.company_id,
            run_id,
        )
        .await?;
    }
    Ok(Ok(TerminalBreakGlassOutcome {
        evidence,
        created: true,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_os::bead_correlation::{link_bead_to_task, stamp_completion};
    use crate::company_os::bead_outbox::{
        begin_execution, prepare, settle_execution, ExecutionObservation, Operation, PrepareRequest,
    };
    use sqlx::PgPool;

    mod break_glass_replay_regression_tests;
    mod break_glass_security_regression_tests;
    mod feedback_derivation_regression_tests;
    mod outbox_evidence_regression_tests;
    mod stale_close_reopen_regression_tests;
    mod terminal_link_reopen_race_regression_tests;
    mod trace_derivation_reconciliation_tests;

    async fn seed(pool: &PgPool, slug: &str) -> (Uuid, Uuid) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .unwrap();
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'terminal task','open',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        (company_id, task_id)
    }

    async fn successful_run(pool: &PgPool, company_id: Uuid, task_id: Uuid) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,status,external_system) VALUES($1,$2,'settlement_pending','test') RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn link_and_settle_close(
        pool: &PgPool,
        company_id: Uuid,
        task_id: Uuid,
        bead_id: &str,
        run_id: Uuid,
        suffix: &str,
        reconciled: bool,
        receipt_origin: &str,
    ) -> Uuid {
        link_bead_to_task(pool, company_id, bead_id, task_id, "test", "owner")
            .await
            .unwrap();
        stamp_completion(pool, company_id, bead_id, run_id, "owner")
            .await
            .unwrap();
        sqlx::query(
            r#"UPDATE tasks
               SET state='close_pending', terminal_run_id=$2
               WHERE company_id=$1 AND id=$3
                 AND state IN ('open','close_pending')"#,
        )
        .bind(company_id)
        .bind(run_id)
        .bind(task_id)
        .execute(pool)
        .await
        .unwrap();
        let terminal_generation: i64 =
            sqlx::query_scalar("SELECT terminal_generation FROM tasks WHERE id=$1")
                .bind(task_id)
                .fetch_one(pool)
                .await
                .unwrap();
        let receipt_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO governance_events(
                   company_id,actor,action,subject_type,subject_id,payload,severity,origin
               ) VALUES(
                   $1,'owner','authored_bead_outbox_prepared','bead',$2,
                   jsonb_build_object(
                       'schema','company_os.bead_outbox.v1',
                       'operation','close',
                       'task_id',$3::text,
                       'run_id',$4::text,
                       'task_terminal_generation',$5::bigint
                   ),
                   'info',$6
               )
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(bead_id)
        .bind(task_id)
        .bind(run_id)
        .bind(terminal_generation)
        .bind(receipt_origin)
        .fetch_one(pool)
        .await
        .unwrap();
        let operation_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_bead_outbox_operations(
                   company_id,bead_id,task_id,run_id,operation,idempotency_key,
                   request_hash,status,receipt_id,created_by
               ) VALUES(
                   $1,$2,$3,$4,'close',$5,$6,'prepared',$7,'owner'
               ) RETURNING id"#,
        )
        .bind(company_id)
        .bind(bead_id)
        .bind(task_id)
        .bind(run_id)
        .bind(format!("close-{suffix}"))
        .bind("a".repeat(64))
        .bind(receipt_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let attempt_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_bead_outbox_attempts(
                   operation_id,attempt_number,execution_key,executor_identity,
                   executor_version,expected_before,expected_after
               ) VALUES($1,1,$2,'test','v1','in_progress','closed') RETURNING id"#,
        )
        .bind(operation_id)
        .bind(format!("execution-{suffix}"))
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO company_bead_outbox_events(operation_id,sequence,kind) VALUES($1,0,'prepared')",
        )
        .bind(operation_id)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query("UPDATE company_bead_outbox_operations SET status='executing' WHERE id=$1")
            .bind(operation_id)
            .execute(pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO company_bead_outbox_events(operation_id,sequence,kind) VALUES($1,1,'executing')",
        )
        .bind(operation_id)
        .execute(pool)
        .await
        .unwrap();
        if reconciled {
            sqlx::query(
                r#"INSERT INTO company_bead_outbox_attempt_results(
                       attempt_id,resolution_hash,classification,external_status,
                       gate_evidence_digest,detail
                   ) VALUES(
                       $1,$2,'ambiguous','unknown',$3,
                       jsonb_build_object(
                           'schema','company_os.bead_outbox_observation.v1',
                           'classification','ambiguous','external_status','unknown',
                           'gate_evidence_digest',$3::text
                       )
                   )"#,
            )
            .bind(attempt_id)
            .bind("c".repeat(64))
            .bind("b".repeat(64))
            .execute(pool)
            .await
            .unwrap();
            sqlx::query(
                r#"UPDATE company_bead_outbox_operations
                   SET status='reconciliation_required',
                       external_observation=jsonb_build_object(
                           'schema','company_os.bead_outbox_observation.v1',
                           'classification','ambiguous',
                           'external_status','unknown',
                           'gate_evidence_digest',$2::text
                       ),
                       resolution_hash=$3
                   WHERE id=$1"#,
            )
            .bind(operation_id)
            .bind("b".repeat(64))
            .bind("c".repeat(64))
            .execute(pool)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO company_bead_outbox_events(operation_id,sequence,kind) VALUES($1,2,'reconciliation_required')",
            )
            .bind(operation_id)
            .execute(pool)
            .await
            .unwrap();
        }
        sqlx::query(
            r#"INSERT INTO company_bead_outbox_attempt_results(
                   attempt_id,resolution_hash,classification,external_status,
                   gate_evidence_digest,detail
               ) VALUES(
                   $1,$2,$3,'closed',$4,
                   jsonb_build_object(
                       'schema','company_os.bead_outbox_observation.v1',
                       'classification',$3::text,'external_status','closed',
                       'gate_evidence_digest',$4::text
                   )
               )"#,
        )
        .bind(attempt_id)
        .bind("d".repeat(64))
        .bind(if reconciled {
            "lost_success"
        } else {
            "applied"
        })
        .bind("b".repeat(64))
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            r#"UPDATE company_bead_outbox_operations
               SET status='applied',
                   external_observation=jsonb_build_object(
                       'schema','company_os.bead_outbox_observation.v1',
                       'classification',$2::text,
                       'external_status','closed',
                       'gate_evidence_digest',$3::text
                   ),
                   resolution_hash=$4
               WHERE id=$1"#,
        )
        .bind(operation_id)
        .bind(if reconciled {
            "lost_success"
        } else {
            "applied"
        })
        .bind("b".repeat(64))
        .bind("d".repeat(64))
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO company_bead_outbox_events(operation_id,sequence,kind) VALUES($1,$2,$3)",
        )
        .bind(operation_id)
        .bind(if reconciled { 3_i64 } else { 2_i64 })
        .bind(if reconciled {
            "reconciled_applied"
        } else {
            "applied"
        })
        .execute(pool)
        .await
        .unwrap();
        operation_id
    }

    async fn insert_pending_close(
        pool: &PgPool,
        company_id: Uuid,
        task_id: Uuid,
        bead_id: &str,
        run_id: Uuid,
        suffix: &str,
    ) -> Uuid {
        let terminal_generation: i64 =
            sqlx::query_scalar("SELECT terminal_generation FROM tasks WHERE id=$1")
                .bind(task_id)
                .fetch_one(pool)
                .await
                .unwrap();
        let receipt_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO governance_events(
                   company_id,actor,action,subject_type,subject_id,payload,severity,origin
               ) VALUES(
                   $1,'owner','authored_bead_outbox_prepared','bead',$2,
                   jsonb_build_object(
                       'schema','company_os.bead_outbox.v1',
                       'operation','close',
                       'task_id',$3::text,
                       'run_id',$4::text,
                       'task_terminal_generation',$5::bigint
                   ),
                   'info','system'
               )
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(bead_id)
        .bind(task_id)
        .bind(run_id)
        .bind(terminal_generation)
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query_scalar(
            r#"INSERT INTO company_bead_outbox_operations(
                   company_id,bead_id,task_id,run_id,operation,idempotency_key,
                   request_hash,status,receipt_id,created_by
               ) VALUES($1,$2,$3,$4,'close',$5,$6,'prepared',$7,'owner')
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(bead_id)
        .bind(task_id)
        .bind(run_id)
        .bind(format!("close-{suffix}"))
        .bind("c".repeat(64))
        .bind(receipt_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn unlinked_tasks_keep_their_ordinary_terminal_path(pool: PgPool) {
        let (company_id, task_id) = seed(&pool, "terminal-unlinked").await;
        let mut tx = pool.begin().await.unwrap();
        let proof =
            settle_task_terminal_tx(&mut tx, company_id, task_id, TerminalTaskState::Done, None)
                .await
                .unwrap()
                .unwrap();
        assert_eq!(proof.linked_beads(), 0);
        tx.commit().await.unwrap();
        let state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(state, "done");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn trigger_and_validator_refuse_a_link_without_close(pool: PgPool) {
        let (company_id, task_id) = seed(&pool, "terminal-missing-close").await;
        link_bead_to_task(
            &pool,
            company_id,
            "hsm-terminal-missing",
            task_id,
            "test",
            "owner",
        )
        .await
        .unwrap();
        let error = sqlx::query("UPDATE tasks SET state='done' WHERE id=$1")
            .bind(task_id)
            .execute(&pool)
            .await
            .expect_err("database trigger must fail closed");
        assert!(error.to_string().contains("terminal settlement refused"));

        let mut tx = pool.begin().await.unwrap();
        let refusal = validate_task_terminal_settlement_tx(&mut tx, company_id, task_id, None)
            .await
            .unwrap()
            .unwrap_err();
        assert_eq!(refusal, TerminalSettlementRefusal::ExternalCloseUnsettled);
        tx.rollback().await.unwrap();
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn every_link_accepts_applied_and_reconciled_close_evidence(pool: PgPool) {
        let (company_id, task_id) = seed(&pool, "terminal-every-link").await;
        let run_id = successful_run(&pool, company_id, task_id).await;
        link_bead_to_task(
            &pool,
            company_id,
            "hsm-terminal-applied",
            task_id,
            "test",
            "owner",
        )
        .await
        .unwrap();
        link_bead_to_task(
            &pool,
            company_id,
            "hsm-terminal-reconciled",
            task_id,
            "test",
            "owner",
        )
        .await
        .unwrap();
        link_and_settle_close(
            &pool,
            company_id,
            task_id,
            "hsm-terminal-applied",
            run_id,
            "applied",
            false,
            "system",
        )
        .await;
        link_and_settle_close(
            &pool,
            company_id,
            task_id,
            "hsm-terminal-reconciled",
            run_id,
            "reconciled",
            true,
            "system",
        )
        .await;

        let mut tx = pool.begin().await.unwrap();
        let proof = settle_task_terminal_tx(
            &mut tx,
            company_id,
            task_id,
            TerminalTaskState::Closed,
            Some(run_id),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(proof.linked_beads(), 2);
        assert_eq!(proof.expected_run_id, Some(run_id));
        assert!(proof.links.iter().all(|link| link.violation.is_none()));
        tx.commit().await.unwrap();
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn newer_pending_close_invalidates_older_applied_close(pool: PgPool) {
        let (company_id, task_id) = seed(&pool, "terminal-latest-close").await;
        let bead_id = "hsm-terminal-latest";
        let run_id = successful_run(&pool, company_id, task_id).await;
        link_and_settle_close(
            &pool,
            company_id,
            task_id,
            bead_id,
            run_id,
            "older-applied",
            false,
            "system",
        )
        .await;
        insert_pending_close(&pool, company_id, task_id, bead_id, run_id, "newer-pending").await;

        let mut tx = pool.begin().await.unwrap();
        let refusal =
            validate_task_terminal_settlement_tx(&mut tx, company_id, task_id, Some(run_id))
                .await
                .unwrap()
                .unwrap_err();
        assert_eq!(refusal, TerminalSettlementRefusal::ExternalCloseUnsettled);
        tx.rollback().await.unwrap();
        assert!(sqlx::query("UPDATE tasks SET state='done' WHERE id=$1")
            .bind(task_id)
            .execute(&pool)
            .await
            .is_err());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn expected_run_rejects_another_successful_runs_close(pool: PgPool) {
        let (company_id, task_id) = seed(&pool, "terminal-wrong-run").await;
        let settled_run = successful_run(&pool, company_id, task_id).await;
        let expected_run = successful_run(&pool, company_id, task_id).await;
        link_and_settle_close(
            &pool,
            company_id,
            task_id,
            "hsm-terminal-wrong-run",
            settled_run,
            "wrong-run",
            false,
            "system",
        )
        .await;

        let mut tx = pool.begin().await.unwrap();
        let links = terminal_link_evidence_tx(&mut tx, company_id, task_id, Some(expected_run))
            .await
            .unwrap();
        assert_eq!(
            links[0].violation.as_deref(),
            Some("external_close_wrong_run")
        );
        let refusal = validate_locked_task_terminal_settlement_tx(
            &mut tx,
            company_id,
            task_id,
            "open".into(),
            Some(expected_run),
        )
        .await
        .unwrap()
        .unwrap_err();
        assert_eq!(refusal, TerminalSettlementRefusal::ExternalCloseUnsettled);
        tx.rollback().await.unwrap();
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn external_origin_receipts_cannot_satisfy_terminal_settlement(pool: PgPool) {
        let (company_id, task_id) = seed(&pool, "terminal-external-origin").await;
        let run_id = successful_run(&pool, company_id, task_id).await;
        let operation_id = link_and_settle_close(
            &pool,
            company_id,
            task_id,
            "hsm-terminal-external-origin",
            run_id,
            "external-origin",
            false,
            "external",
        )
        .await;
        let _ = operation_id;

        let receipt_mutation = sqlx::query(
            r#"UPDATE governance_events
               SET origin='system'
               WHERE id=(SELECT receipt_id FROM company_bead_outbox_operations WHERE id=$1)"#,
        )
        .bind(operation_id)
        .execute(&pool)
        .await;
        assert!(
            receipt_mutation.is_err(),
            "governance receipts are immutable"
        );
        let operation_mutation = sqlx::query(
            "UPDATE company_bead_outbox_operations SET bead_id='rewritten' WHERE id=$1",
        )
        .bind(operation_id)
        .execute(&pool)
        .await;
        assert!(
            operation_mutation.is_err(),
            "outbox operation identity is immutable"
        );

        let mut tx = pool.begin().await.unwrap();
        let links = terminal_link_evidence_tx(&mut tx, company_id, task_id, Some(run_id))
            .await
            .unwrap();
        assert_eq!(
            links[0].violation.as_deref(),
            Some("external_close_preparation_receipt_invalid")
        );
        tx.rollback().await.unwrap();
        assert!(sqlx::query("UPDATE tasks SET state='done' WHERE id=$1")
            .bind(task_id)
            .execute(&pool)
            .await
            .is_err());
    }

    fn owner_governance(actor: &str, token_id: Uuid) -> Value {
        json!({
            "auth_mode": "principal_token",
            "principal_token_id": token_id,
            "authenticated_principal": actor,
            "scope": "company_os:tasks",
            "identity": {"kind":"company_agent"},
        })
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn break_glass_is_receipted_append_only_and_not_reusable(pool: PgPool) {
        let (company_id, task_id) = seed(&pool, "terminal-break-glass").await;
        let owner_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,title,status) VALUES($1,'owner','owner','Owner','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let token_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'owner',$2,'test','company_agent',$3) RETURNING id",
        )
        .bind(company_id)
        .bind("terminal-break-glass-owner-token-hash")
        .bind(owner_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        link_bead_to_task(
            &pool,
            company_id,
            "hsm-terminal-break-glass",
            task_id,
            "test",
            "owner",
        )
        .await
        .unwrap();
        let run_id = successful_run(&pool, company_id, task_id).await;
        stamp_completion(
            &pool,
            company_id,
            "hsm-terminal-break-glass",
            run_id,
            "owner",
        )
        .await
        .unwrap();
        sqlx::query("UPDATE tasks SET state='close_pending',terminal_run_id=$2 WHERE id=$1")
            .bind(task_id)
            .bind(run_id)
            .execute(&pool)
            .await
            .unwrap();
        let governance = owner_governance("owner", token_id);
        let mut tx = pool.begin().await.unwrap();
        let outcome = break_glass_task_terminal_tx(
            &mut tx,
            TerminalBreakGlassRequest {
                company_id,
                task_id,
                target_state: TerminalTaskState::Done,
                expected_run_id: Some(run_id),
                actor: "owner",
                reason: "External ledger is unavailable during an operator-declared incident.",
                idempotency_key: "terminal-break-glass-1",
                governance: &governance,
            },
        )
        .await
        .unwrap()
        .unwrap();
        assert!(outcome.created);
        assert_eq!(
            outcome.evidence.residual_inconsistency[0]["violation"],
            "external_close_missing"
        );
        tx.commit().await.unwrap();

        let receipt: (String, String) =
            sqlx::query_as("SELECT action,severity FROM governance_events WHERE id=$1")
                .bind(outcome.evidence.receipt_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(receipt, (BREAK_GLASS_ACTION.into(), "warn".into()));
        assert!(sqlx::query(
            "UPDATE company_task_terminal_break_glass SET reason='rewritten' WHERE id=$1",
        )
        .bind(outcome.evidence.id)
        .execute(&pool)
        .await
        .is_err());

        let mut replay_tx = pool.begin().await.unwrap();
        let replay = break_glass_task_terminal_tx(
            &mut replay_tx,
            TerminalBreakGlassRequest {
                company_id,
                task_id,
                target_state: TerminalTaskState::Done,
                expected_run_id: Some(run_id),
                actor: "owner",
                reason: "External ledger is unavailable during an operator-declared incident.",
                idempotency_key: "terminal-break-glass-1",
                governance: &governance,
            },
        )
        .await
        .unwrap()
        .unwrap();
        assert!(!replay.created);
        assert_eq!(replay.evidence.id, outcome.evidence.id);
        replay_tx.rollback().await.unwrap();

        sqlx::query("UPDATE tasks SET state='open' WHERE id=$1")
            .bind(task_id)
            .execute(&pool)
            .await
            .unwrap();
        let stale = sqlx::query("UPDATE tasks SET state='done' WHERE id=$1")
            .bind(task_id)
            .execute(&pool)
            .await;
        assert!(
            stale.is_err(),
            "prior-transaction evidence cannot be reused"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn terminal_task_cannot_gain_a_new_link_even_inside_one_transaction(pool: PgPool) {
        let (company_id, task_id) = seed(&pool, "terminal-link-after-done").await;
        let mut tx = pool.begin().await.unwrap();
        settle_task_terminal_tx(&mut tx, company_id, task_id, TerminalTaskState::Done, None)
            .await
            .unwrap()
            .unwrap();
        let receipt_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO governance_events(
                   company_id,actor,action,subject_type,subject_id,payload,severity,origin
               ) VALUES(
                   $1,'owner','authored_bead_link','bead','hsm-link-after-done',
                   jsonb_build_object('task_id',$2::text),'info','system'
               ) RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        let linked = sqlx::query(
            r#"INSERT INTO bead_task_correlations(
                   company_id,bead_id,task_id,receipt_id,phase,provenance,created_by
               ) VALUES($1,'hsm-link-after-done',$2,$3,'linked','test','owner')"#,
        )
        .bind(company_id)
        .bind(task_id)
        .bind(receipt_id)
        .execute(&mut *tx)
        .await;
        assert!(
            linked.is_err(),
            "terminal task link insertion must fail closed"
        );
        tx.rollback().await.unwrap();
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn idempotency_advisory_lock_namespaces_do_not_collide(pool: PgPool) {
        let company_id = Uuid::new_v4();
        let key = "shared-user-idempotency-key";
        let mut flywheel = pool.begin().await.unwrap();
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1),hashtext($2))")
            .bind(company_id.to_string())
            .bind(key)
            .execute(&mut *flywheel)
            .await
            .unwrap();

        let mut terminal = pool.begin().await.unwrap();
        let break_glass_available: bool =
            sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(hashtext($1),hashtext($2))")
                .bind(company_id.to_string())
                .bind(format!("terminal_break_glass:{key}"))
                .fetch_one(&mut *terminal)
                .await
                .unwrap();
        let outbox_available: bool =
            sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(hashtext($1),hashtext($2))")
                .bind(company_id.to_string())
                .bind(format!("bead_outbox:{key}"))
                .fetch_one(&mut *terminal)
                .await
                .unwrap();
        assert!(break_glass_available && outbox_available);
        terminal.rollback().await.unwrap();
        flywheel.rollback().await.unwrap();
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn terminal_context_is_trigger_owned_and_run_is_task_scoped(pool: PgPool) {
        let (company_id, task_id) = seed(&pool, "terminal-context-owned").await;
        let other_task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'other task','open',2) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let run_id = successful_run(&pool, company_id, task_id).await;
        let other_run_id = successful_run(&pool, company_id, other_task_id).await;

        sqlx::query("UPDATE tasks SET state='close_pending',terminal_run_id=$2 WHERE id=$1")
            .bind(task_id)
            .bind(run_id)
            .execute(&pool)
            .await
            .unwrap();
        let generation: i64 =
            sqlx::query_scalar("SELECT terminal_generation FROM tasks WHERE id=$1")
                .bind(task_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(generation, 1);

        assert!(sqlx::query(
            "UPDATE tasks SET terminal_generation=terminal_generation+1 WHERE id=$1",
        )
        .bind(task_id)
        .execute(&pool)
        .await
        .is_err());
        assert!(
            sqlx::query("UPDATE tasks SET terminal_run_id=$2 WHERE id=$1")
                .bind(task_id)
                .bind(other_run_id)
                .execute(&pool)
                .await
                .is_err()
        );

        sqlx::query("UPDATE tasks SET state='done' WHERE id=$1")
            .bind(task_id)
            .execute(&pool)
            .await
            .unwrap();
        assert!(
            sqlx::query("UPDATE tasks SET terminal_run_id=NULL WHERE id=$1")
                .bind(task_id)
                .execute(&pool)
                .await
                .is_err()
        );
        assert!(sqlx::query(
            "UPDATE tasks SET terminal_generation=terminal_generation+1 WHERE id=$1",
        )
        .bind(task_id)
        .execute(&pool)
        .await
        .is_err());

        sqlx::query("UPDATE tasks SET state='open' WHERE id=$1")
            .bind(task_id)
            .execute(&pool)
            .await
            .unwrap();
        let reopened: (Option<Uuid>, i64) =
            sqlx::query_as("SELECT terminal_run_id,terminal_generation FROM tasks WHERE id=$1")
                .bind(task_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(reopened, (None, 1));

        let receipt_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO governance_events(
                   company_id,actor,action,subject_type,subject_id,payload,severity,origin
               ) VALUES($1,'owner','test_break_glass_binding','task',$2,'{}','warn','system')
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(sqlx::query(
            r#"INSERT INTO company_task_terminal_break_glass(
                   company_id,task_id,from_state,to_state,expected_run_id,terminal_generation,
                   reason,actor,idempotency_key,request_hash,
                   residual_inconsistency,receipt_id
               ) VALUES($1,$2,'open','done',$3,$4,'test','owner',$5,$6,$7,$8)"#,
        )
        .bind(company_id)
        .bind(task_id)
        .bind(other_run_id)
        .bind(reopened.1)
        .bind("wrong-task-run")
        .bind("a".repeat(64))
        .bind(sqlx::types::Json(json!([{"violation":"test"}])))
        .bind(receipt_id)
        .execute(&pool)
        .await
        .is_err());
    }
}
