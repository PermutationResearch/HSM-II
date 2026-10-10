//! Durable AgentChat input queue.
//!
//! This is intentionally a runtime projection, not a replacement for the
//! Company OS task/event ledger. Inputs are append-only, idempotent, and
//! claimed under a short-lived per-thread lease. The model is invoked only by
//! the separate obtain operation in http_companies.

use serde::Serialize;
use serde_json::json;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::work_package_governance::redact_text;

const MAX_INPUT_BYTES: usize = 64 * 1024;
const MAX_INPUTS_PER_RESPONSE: i64 = 64;
const CLAIM_LEASE_SECONDS: i64 = 300;

#[derive(Debug)]
pub enum QueueError {
    Database(sqlx::Error),
    Conflict(&'static str),
    Invalid(&'static str),
    /// The company stopped agent work (kill switch); nothing was claimed.
    Stopped(&'static str),
}

impl QueueError {
    /// HTTP status for a refused enqueue or claim.
    pub fn status(&self) -> axum::http::StatusCode {
        match self {
            Self::Database(_) => axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            Self::Conflict(_) => axum::http::StatusCode::CONFLICT,
            Self::Invalid(_) => axum::http::StatusCode::BAD_REQUEST,
            Self::Stopped(_) => axum::http::StatusCode::LOCKED,
        }
    }
}

impl std::fmt::Display for QueueError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Database(error) => write!(f, "database error: {error}"),
            Self::Conflict(message) | Self::Invalid(message) | Self::Stopped(message) => {
                f.write_str(message)
            }
        }
    }
}

impl std::error::Error for QueueError {}

impl From<sqlx::Error> for QueueError {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error)
    }
}

#[derive(Clone, Debug, Serialize, sqlx::FromRow)]
pub struct QueuedInput {
    pub id: Uuid,
    pub kind: String,
    pub content: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct EnqueueOutcome {
    pub input_id: Uuid,
    pub created: bool,
}

fn validate_kind(kind: &str) -> Result<&str, QueueError> {
    let kind = kind.trim();
    if matches!(kind, "user" | "tool" | "webhook" | "timer" | "context") {
        Ok(kind)
    } else {
        Err(QueueError::Invalid(
            "input_kind must be user, tool, webhook, timer, or context",
        ))
    }
}

/// Append an input without starting a model turn.
pub async fn enqueue(
    pool: &PgPool,
    company_id: Uuid,
    thread_id: Uuid,
    actor: &str,
    kind: &str,
    content: &str,
    idempotency_key: &str,
) -> Result<EnqueueOutcome, QueueError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let outcome = enqueue_tx(
        &mut tx,
        company_id,
        thread_id,
        actor,
        kind,
        content,
        idempotency_key,
    )
    .await?;
    tx.commit().await?;
    Ok(outcome)
}

pub(crate) async fn enqueue_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    thread_id: Uuid,
    actor: &str,
    kind: &str,
    content: &str,
    idempotency_key: &str,
) -> Result<EnqueueOutcome, QueueError> {
    let kind = validate_kind(kind)?;
    let content = redact_text(content.trim());
    if content.is_empty() {
        return Err(QueueError::Invalid("message is required"));
    }
    if content.len() > MAX_INPUT_BYTES {
        return Err(QueueError::Invalid("message exceeds the input byte limit"));
    }
    let idempotency_key = idempotency_key.trim();
    if idempotency_key.is_empty() {
        return Err(QueueError::Invalid("idempotency_key is required"));
    }

    let thread_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM chat_threads WHERE id=$1 AND company_id=$2)",
    )
    .bind(thread_id)
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await?;
    if !thread_exists {
        return Err(QueueError::Invalid("chat thread not found for company"));
    }

    let input_id = Uuid::new_v4();
    let inserted: Option<Uuid> = sqlx::query_scalar(
        r#"INSERT INTO agent_chat_inputs
             (id, company_id, thread_id, actor, kind, content, idempotency_key)
           VALUES ($1,$2,$3,$4,$5,$6,$7)
           ON CONFLICT (company_id, idempotency_key) DO NOTHING
           RETURNING id"#,
    )
    .bind(input_id)
    .bind(company_id)
    .bind(thread_id)
    .bind(actor)
    .bind(kind)
    .bind(&content)
    .bind(idempotency_key)
    .fetch_optional(&mut **tx)
    .await?;

    let Some(input_id) = inserted else {
        let existing: Option<(Uuid, Uuid, String, String)> = sqlx::query_as(
            "SELECT id, thread_id, kind, content FROM agent_chat_inputs
             WHERE company_id=$1 AND idempotency_key=$2",
        )
        .bind(company_id)
        .bind(idempotency_key)
        .fetch_optional(&mut **tx)
        .await?;
        let Some((existing_id, existing_thread, existing_kind, existing_content)) = existing else {
            return Err(QueueError::Conflict(
                "input idempotency conflict could not be replayed",
            ));
        };
        if existing_thread != thread_id || existing_kind != kind || existing_content != content {
            return Err(QueueError::Conflict(
                "idempotency_key is already bound to a different input",
            ));
        }
        return Ok(EnqueueOutcome {
            input_id: existing_id,
            created: false,
        });
    };

    sqlx::query(
        r#"INSERT INTO governance_events
             (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1,$2,'agent_chat_input_queued','agent_chat_input',$3,$4,'info','system')"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(input_id.to_string())
    .bind(sqlx::types::Json(json!({
        "schema": "company_os.agent_chat_input_queued.v1",
        "thread_id": thread_id,
        "input_id": input_id,
        "kind": kind,
        "idempotency_key": idempotency_key,
    })))
    .execute(&mut **tx)
    .await?;
    sqlx::query("UPDATE chat_threads SET updated_at=now() WHERE id=$1 AND company_id=$2")
        .bind(thread_id)
        .bind(company_id)
        .execute(&mut **tx)
        .await?;

    Ok(EnqueueOutcome {
        input_id,
        created: true,
    })
}

/// Claim all currently pending inputs for one thread for a single response.
/// An expired claim is recoverable; a live claim prevents concurrent model
/// turns from consuming different slices of one conversation simultaneously.
pub async fn claim(
    pool: &PgPool,
    company_id: Uuid,
    thread_id: Uuid,
    run_id: Uuid,
) -> Result<Vec<QueuedInput>, QueueError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let inputs = claim_tx(&mut tx, company_id, thread_id, run_id, None).await?;
    tx.commit().await?;
    Ok(inputs)
}

/// Unattended continuations may consume only journal-owned completion inputs
/// for their sealed source run, never arbitrary messages queued by another actor.
pub(crate) async fn claim_completed_tools(
    pool: &PgPool,
    company_id: Uuid,
    thread_id: Uuid,
    run_id: Uuid,
    source_run_id: Uuid,
) -> Result<Vec<QueuedInput>, QueueError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let inputs = claim_tx(&mut tx, company_id, thread_id, run_id, Some(source_run_id)).await?;
    tx.commit().await?;
    Ok(inputs)
}

/// Run admission must recheck ownership after any semaphore/routing wait.
/// Holding the same thread lock as claim() closes the lease-reclaim race.
pub(crate) async fn validate_turn_claim_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    thread_id: Uuid,
    run_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT id FROM chat_threads WHERE company_id=$1 AND id=$2 FOR UPDATE")
        .bind(company_id)
        .bind(thread_id)
        .fetch_one(&mut **tx)
        .await?;
    let owned: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM agent_chat_turn_claims claim
         WHERE claim.company_id=$1 AND claim.thread_id=$2 AND claim.run_id=$3
           AND EXISTS(SELECT 1 FROM agent_chat_inputs input WHERE input.company_id=$1
             AND input.thread_id=$2 AND input.claim_run_id=$3 AND input.state='claimed'))",
    )
    .bind(company_id)
    .bind(thread_id)
    .bind(run_id)
    .fetch_one(&mut **tx)
    .await?;
    if !owned {
        return Err(sqlx::Error::Protocol(
            "AgentChat queue claim changed before run admission".into(),
        ));
    }
    Ok(())
}

/// Direct responses publish and obtain their input atomically. A busy thread,
/// replayed consumed input, or full batch must not leave a new pending message.
pub async fn enqueue_and_claim(
    pool: &PgPool,
    company_id: Uuid,
    thread_id: Uuid,
    run_id: Uuid,
    actor: &str,
    content: &str,
    idempotency_key: &str,
) -> Result<(Uuid, Vec<QueuedInput>), QueueError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    // Acquire the strong parent lock before INSERT takes its FK KEY SHARE
    // lock; upgrading after enqueue can deadlock with another intake.
    sqlx::query("SELECT id FROM chat_threads WHERE id=$1 AND company_id=$2 FOR UPDATE")
        .bind(thread_id)
        .bind(company_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(QueueError::Invalid("chat thread not found for company"))?;
    let input = enqueue_tx(
        &mut tx,
        company_id,
        thread_id,
        actor,
        "user",
        content,
        idempotency_key,
    )
    .await?;
    let inputs = claim_tx(&mut tx, company_id, thread_id, run_id, None).await?;
    if !inputs.iter().any(|claimed| claimed.id == input.input_id) {
        return Err(QueueError::Conflict(
            "direct input is already consumed or outside the next pending batch",
        ));
    }
    tx.commit().await?;
    Ok((input.input_id, inputs))
}

async fn claim_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    thread_id: Uuid,
    run_id: Uuid,
    completion_source: Option<Uuid>,
) -> Result<Vec<QueuedInput>, QueueError> {
    sqlx::query("SELECT id FROM chat_threads WHERE id=$1 AND company_id=$2 FOR UPDATE")
        .bind(thread_id)
        .bind(company_id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(QueueError::Invalid("chat thread not found for company"))?;

    // The company kill switch stops every agent turn, including chat. Chat is
    // interactive, so it is not bound by autonomy or capacity limits, but a
    // model turn here can still call effectful tools.
    let kill_switch: bool = sqlx::query_scalar(
        "SELECT COALESCE((SELECT kill_switch FROM company_autonomy_policies WHERE company_id=$1), FALSE)",
    )
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await?;
    if kill_switch {
        return Err(QueueError::Stopped(
            "the company kill switch is on, so AgentChat turns are stopped",
        ));
    }

    let live_turn: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM agent_runs WHERE company_id=$1
          AND external_system='operator-chat' AND meta->>'thread_id'=$2 AND status='running')",
    )
    .bind(company_id)
    .bind(thread_id.to_string())
    .fetch_one(&mut **tx)
    .await?;
    if live_turn {
        return Err(QueueError::Conflict(
            "another AgentChat turn is still running",
        ));
    }

    let expired_runs: Vec<Uuid> = sqlx::query_scalar(
        "DELETE FROM agent_chat_turn_claims
         WHERE company_id=$1 AND thread_id=$2 AND expires_at <= now()
           AND NOT EXISTS (SELECT 1 FROM agent_runs run WHERE run.company_id=$1
                           AND run.id=agent_chat_turn_claims.run_id AND run.status='running')
           AND (NOT EXISTS (SELECT 1 FROM company_tool_cycle_checkpoints checkpoint
                            WHERE checkpoint.company_id=$1 AND checkpoint.run_id=agent_chat_turn_claims.run_id
                              AND checkpoint.record_kind='provider_dispatch_intent')
                OR EXISTS (SELECT 1 FROM agent_runs run WHERE run.company_id=$1
                           AND run.id=agent_chat_turn_claims.run_id
                           AND run.status IN ('success','error','cancelled')))
         RETURNING run_id",
    )
    .bind(company_id)
    .bind(thread_id)
    .fetch_all(&mut **tx)
    .await?;
    for expired_run in expired_runs {
        // Terminal status is monotonic. Do not take a run lock while holding
        // the thread lock: a concurrent terminal writer uses run -> thread.
        if was_dispatched_tx(tx, company_id, expired_run).await? {
            record_reconciliation_required_tx(tx, company_id, thread_id, expired_run).await?;
            continue;
        }
        sqlx::query(
            "UPDATE agent_chat_inputs
                SET state='pending', claim_run_id=NULL, claimed_at=NULL
              WHERE company_id=$1 AND thread_id=$2 AND claim_run_id=$3 AND state='claimed'",
        )
        .bind(company_id)
        .bind(thread_id)
        .bind(expired_run)
        .execute(&mut **tx)
        .await?;
    }
    let claim_inserted = sqlx::query(
        r#"INSERT INTO agent_chat_turn_claims
             (id, company_id, thread_id, run_id, expires_at)
           VALUES ($1,$2,$3,$4,now() + make_interval(secs => $5::double precision))
           ON CONFLICT (company_id, thread_id) DO NOTHING"#,
    )
    .bind(Uuid::new_v4())
    .bind(company_id)
    .bind(thread_id)
    .bind(run_id)
    .bind(CLAIM_LEASE_SECONDS)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    if claim_inserted != 1 {
        return Err(QueueError::Conflict(
            "another AgentChat response is already obtaining this thread",
        ));
    }

    // PostgreSQL does not allow ORDER BY directly on an UPDATE RETURNING.
    // Select the bounded pending set first, then claim those exact IDs.
    let inputs = sqlx::query_as::<_, QueuedInput>(
        "SELECT id, kind, content FROM agent_chat_inputs
         WHERE company_id=$1 AND thread_id=$2 AND state='pending'
           AND ($4::uuid IS NULL OR (kind='tool' AND actor='agent_chat_completion'
             AND EXISTS(SELECT 1 FROM run_execution_events claim
               WHERE claim.company_id=$1 AND claim.run_id=$4
                 AND claim.event_type='tool_result_delivery_claimed'
                 AND claim.payload->>'delivery'='queued_input'
                 AND claim.payload->>'input_id'=agent_chat_inputs.id::text)))
         ORDER BY created_at ASC, id ASC
         LIMIT $3
         FOR UPDATE",
    )
    .bind(company_id)
    .bind(thread_id)
    .bind(MAX_INPUTS_PER_RESPONSE)
    .bind(completion_source)
    .fetch_all(&mut **tx)
    .await?;
    if inputs.is_empty() {
        sqlx::query(
            "DELETE FROM agent_chat_turn_claims WHERE company_id=$1 AND thread_id=$2 AND run_id=$3",
        )
        .bind(company_id)
        .bind(thread_id)
        .bind(run_id)
        .execute(&mut **tx)
        .await?;
        return Err(QueueError::Conflict("no pending AgentChat inputs"));
    }
    let input_ids = inputs.iter().map(|input| input.id).collect::<Vec<_>>();
    sqlx::query(
        "UPDATE agent_chat_inputs SET state='claimed', claim_run_id=$3, claimed_at=now()
         WHERE company_id=$1 AND thread_id=$2 AND state='pending' AND id = ANY($4)",
    )
    .bind(company_id)
    .bind(thread_id)
    .bind(run_id)
    .bind(input_ids)
    .execute(&mut **tx)
    .await?;
    Ok(inputs)
}

pub async fn release(
    pool: &PgPool,
    company_id: Uuid,
    thread_id: Uuid,
    run_id: Uuid,
) -> Result<(), QueueError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    release_tx(&mut tx, company_id, thread_id, run_id).await?;
    tx.commit().await?;
    Ok(())
}

async fn release_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    thread_id: Uuid,
    run_id: Uuid,
) -> Result<(), QueueError> {
    // Canonical run -> thread order. An absent run is the pre-admission case;
    // recheck it after obtaining the thread lock before releasing its claim.
    let run_status: Option<String> = sqlx::query_scalar(
        "SELECT status FROM agent_runs WHERE company_id=$1 AND id=$2
         AND external_system='operator-chat' AND meta->>'thread_id'=$3 FOR UPDATE",
    )
    .bind(company_id)
    .bind(run_id)
    .bind(thread_id.to_string())
    .fetch_optional(&mut **tx)
    .await?;
    sqlx::query("SELECT id FROM chat_threads WHERE company_id=$1 AND id=$2 FOR UPDATE")
        .bind(company_id)
        .bind(thread_id)
        .fetch_one(&mut **tx)
        .await?;
    if run_status.is_none() {
        let appeared: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM agent_runs WHERE company_id=$1 AND id=$2)",
        )
        .bind(company_id)
        .bind(run_id)
        .fetch_one(&mut **tx)
        .await?;
        if appeared {
            return Err(QueueError::Conflict(
                "AgentChat run was admitted while release waited; retry release",
            ));
        }
    }
    let dispatched = was_dispatched_tx(tx, company_id, run_id).await?;
    if dispatched {
        if !matches!(
            run_status.as_deref(),
            Some("success" | "error" | "cancelled")
        ) {
            return Err(QueueError::Conflict(
                "AgentChat dispatch owns these inputs; settle its run before releasing the thread",
            ));
        }
        let removed = sqlx::query(
            "DELETE FROM agent_chat_turn_claims WHERE company_id=$1 AND thread_id=$2 AND run_id=$3",
        )
        .bind(company_id)
        .bind(thread_id)
        .bind(run_id)
        .execute(&mut **tx)
        .await?
        .rows_affected();
        if removed != 0 {
            record_reconciliation_required_tx(tx, company_id, thread_id, run_id).await?;
        }
        return Ok(());
    }
    sqlx::query(
        "UPDATE agent_chat_inputs SET state='pending', claim_run_id=NULL, claimed_at=NULL
         WHERE company_id=$1 AND thread_id=$2 AND claim_run_id=$3 AND state='claimed'",
    )
    .bind(company_id)
    .bind(thread_id)
    .bind(run_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "DELETE FROM agent_chat_turn_claims WHERE company_id=$1 AND thread_id=$2 AND run_id=$3",
    )
    .bind(company_id)
    .bind(thread_id)
    .bind(run_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn was_dispatched_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_tool_cycle_checkpoints WHERE company_id=$1
          AND run_id=$2 AND record_kind='provider_dispatch_intent')",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&mut **tx)
    .await
}

async fn record_reconciliation_required_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    thread_id: Uuid,
    run_id: Uuid,
) -> Result<(), sqlx::Error> {
    // Governance subject is a textual run reference: this writer deliberately
    // takes no run lock or run FK lock under the already-held thread lock.
    super::system_receipts::insert_tx(
        tx,
        company_id,
        "agent_chat_queue",
        "agent_chat_input_reconciliation_required",
        "agent_run",
        &run_id.to_string(),
        json!({"reason": "provider_dispatch_outcome_requires_reconciliation", "run_id": run_id,
            "thread_id": thread_id, "inputs_replayed": false, "thread_claim_released": true}),
        "warning",
    )
    .await?;
    Ok(())
}

/// Mark a claimed batch consumed and project it into the existing thread
/// history. The legacy transcript has only user/assistant roles; the durable
/// queue retains the original input kind separately.
pub async fn settle(
    pool: &PgPool,
    company_id: Uuid,
    thread_id: Uuid,
    run_id: Uuid,
    reply: &str,
) -> Result<(), QueueError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    // Parent run first, then thread: publish terminal state, reply and consumed
    // inputs together. A failed suffix rolls the entire settlement back.
    super::prompt_receipts::settle_agent_chat_run_tx(&mut tx, company_id, run_id, "success")
        .await?;
    sqlx::query("SELECT id FROM chat_threads WHERE company_id=$1 AND id=$2 FOR UPDATE")
        .bind(company_id)
        .bind(thread_id)
        .fetch_one(&mut *tx)
        .await?;
    let inputs = sqlx::query_as::<_, QueuedInput>(
        "SELECT id, kind, content FROM agent_chat_inputs
         WHERE company_id=$1 AND thread_id=$2 AND claim_run_id=$3 AND state='claimed'
         ORDER BY created_at ASC, id ASC",
    )
    .bind(company_id)
    .bind(thread_id)
    .bind(run_id)
    .fetch_all(&mut *tx)
    .await?;
    if inputs.is_empty() {
        return Err(QueueError::Conflict(
            "AgentChat input claim is missing or expired",
        ));
    }
    for input in &inputs {
        let projected = format!("[{} input]\n{}", input.kind, input.content);
        sqlx::query(
            "INSERT INTO chat_thread_messages (thread_id, role, content)
             VALUES ($1,'user',$2)",
        )
        .bind(thread_id)
        .bind(projected)
        .execute(&mut *tx)
        .await?;
    }
    // Commit the response with its consumed inputs before terminal-run wakeup
    // allows a completion to obtain the thread and load its history.
    sqlx::query(
        "INSERT INTO chat_thread_messages (thread_id,role,content,created_at)
         VALUES ($1,'assistant',$2,clock_timestamp())",
    )
    .bind(thread_id)
    .bind(reply)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE chat_threads SET updated_at=clock_timestamp() WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(thread_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE agent_chat_inputs SET state='consumed', consumed_at=now()
         WHERE company_id=$1 AND thread_id=$2 AND claim_run_id=$3 AND state='claimed'",
    )
    .bind(company_id)
    .bind(thread_id)
    .bind(run_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "DELETE FROM agent_chat_turn_claims WHERE company_id=$1 AND thread_id=$2 AND run_id=$3",
    )
    .bind(company_id)
    .bind(thread_id)
    .bind(run_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn seed(pool: &PgPool) -> (Uuid, Uuid) {
        let company: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,'Queue regression') RETURNING id",
        )
        .bind(format!("queue-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .unwrap();
        let thread: Uuid = sqlx::query_scalar(
            "INSERT INTO chat_threads(company_id,actor) VALUES($1,'owner') RETURNING id",
        )
        .bind(company)
        .fetch_one(pool)
        .await
        .unwrap();
        (company, thread)
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn the_company_kill_switch_stops_chat_turns(pool: PgPool) {
        let (company, thread) = seed(&pool).await;
        sqlx::query(
            "INSERT INTO company_autonomy_policies(company_id,autonomy_enabled,kill_switch) VALUES($1,true,true)",
        )
        .bind(company)
        .execute(&pool)
        .await
        .unwrap();

        let refused = enqueue_and_claim(
            &pool,
            company,
            thread,
            Uuid::new_v4(),
            "owner",
            "send the invoice",
            "stopped-1",
        )
        .await
        .expect_err("a chat turn must not start while the kill switch is on");
        assert!(matches!(refused, QueueError::Stopped(_)), "{refused}");
        assert_eq!(refused.status(), axum::http::StatusCode::LOCKED);
        let queued: i64 =
            sqlx::query_scalar("SELECT count(*) FROM agent_chat_inputs WHERE company_id=$1")
                .bind(company)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            queued, 0,
            "a stopped direct turn leaves nothing claimed or queued"
        );

        sqlx::query("UPDATE company_autonomy_policies SET kill_switch=false WHERE company_id=$1")
            .bind(company)
            .execute(&pool)
            .await
            .unwrap();
        enqueue_and_claim(
            &pool,
            company,
            thread,
            Uuid::new_v4(),
            "owner",
            "send the invoice",
            "stopped-2",
        )
        .await
        .expect("chat resumes when the kill switch is off");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn concurrent_direct_inputs_publish_only_the_obtained_message(pool: PgPool) {
        let (company, thread) = seed(&pool).await;
        let first_run = Uuid::new_v4();
        let second_run = Uuid::new_v4();
        let (first, second) = tokio::join!(
            enqueue_and_claim(
                &pool,
                company,
                thread,
                first_run,
                "owner",
                "first",
                "request-1"
            ),
            enqueue_and_claim(
                &pool,
                company,
                thread,
                second_run,
                "owner",
                "second",
                "request-2"
            ),
        );
        assert_ne!(
            first.is_ok(),
            second.is_ok(),
            "exactly one turn may own the thread"
        );
        let count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM agent_chat_inputs WHERE company_id=$1")
                .bind(company)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            count, 1,
            "refused direct responses must not leave a queued message"
        );
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='agent_chat_input_queued'",
        ).bind(company).fetch_one(&pool).await.unwrap();
        assert_eq!(
            receipts, 1,
            "only committed intake may have an intake receipt"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn consumed_direct_retry_cannot_obtain_an_unrelated_pending_input(pool: PgPool) {
        let (company, thread) = seed(&pool).await;
        let run = Uuid::new_v4();
        enqueue_and_claim(
            &pool,
            company,
            thread,
            run,
            "owner",
            "first",
            "same-request",
        )
        .await
        .unwrap();
        sqlx::query("INSERT INTO agent_runs(id,company_id,external_system,status,meta) VALUES($1,$2,'operator-chat','running','{}')")
            .bind(run).bind(company).execute(&pool).await.unwrap();
        settle(&pool, company, thread, run, "durable reply")
            .await
            .unwrap();
        let tool = enqueue(
            &pool,
            company,
            thread,
            "completion",
            "tool",
            "result",
            "result-1",
        )
        .await
        .unwrap();
        assert!(matches!(
            enqueue_and_claim(
                &pool,
                company,
                thread,
                Uuid::new_v4(),
                "owner",
                "first",
                "same-request"
            )
            .await,
            Err(QueueError::Conflict(_))
        ));
        let next = claim(&pool, company, thread, Uuid::new_v4()).await.unwrap();
        assert_eq!(next.len(), 1);
        assert_eq!(
            next[0].id, tool.input_id,
            "retry must roll back any unrelated claim"
        );
        let history: Vec<(String, String)> = sqlx::query_as(
            "SELECT role,content FROM chat_thread_messages WHERE thread_id=$1 ORDER BY created_at",
        )
        .bind(thread)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            history,
            vec![
                ("user".into(), "[user input]\nfirst".into()),
                ("assistant".into(), "durable reply".into())
            ]
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn expired_predispatch_claim_can_be_obtained_once(pool: PgPool) {
        let (company, thread) = seed(&pool).await;
        let old = Uuid::new_v4();
        let (input, _) =
            enqueue_and_claim(&pool, company, thread, old, "owner", "retry", "request")
                .await
                .unwrap();
        sqlx::query("UPDATE agent_chat_turn_claims SET expires_at=now()-interval '1 second' WHERE company_id=$1")
            .bind(company).execute(&pool).await.unwrap();
        let new_run = Uuid::new_v4();
        let recovered = claim(&pool, company, thread, new_run).await.unwrap();
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].id, input);
        let mut admission = pool.begin().await.unwrap();
        assert!(
            validate_turn_claim_tx(&mut admission, company, thread, old)
                .await
                .is_err(),
            "stale waiter must not start after its lease was reclaimed"
        );
        validate_turn_claim_tx(&mut admission, company, thread, new_run)
            .await
            .unwrap();
        admission.rollback().await.unwrap();
        assert!(matches!(
            claim(&pool, company, thread, Uuid::new_v4()).await,
            Err(QueueError::Conflict(_))
        ));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn automatic_continuation_cannot_obtain_unowned_messages(pool: PgPool) {
        let (company, thread) = seed(&pool).await;
        enqueue(
            &pool,
            company,
            thread,
            "owner",
            "user",
            "new instruction",
            "user-1",
        )
        .await
        .unwrap();
        enqueue(
            &pool,
            company,
            thread,
            "agent_chat_completion",
            "tool",
            "unreceipted tool result",
            "tool-1",
        )
        .await
        .unwrap();
        assert!(matches!(
            claim_completed_tools(&pool, company, thread, Uuid::new_v4(), Uuid::new_v4()).await,
            Err(QueueError::Conflict(_))
        ));
        let authenticated = claim(&pool, company, thread, Uuid::new_v4()).await.unwrap();
        assert_eq!(
            authenticated.len(),
            2,
            "unattended refusal must preserve both inputs for authenticated obtain"
        );
    }

    async fn seed_dispatched_turn(pool: &PgPool, company: Uuid, thread: Uuid) -> (Uuid, Uuid) {
        let run = Uuid::new_v4();
        let (input, _) = enqueue_and_claim(
            pool,
            company,
            thread,
            run,
            "owner",
            "original",
            "original-request",
        )
        .await
        .unwrap();
        let mut tx = pool.begin().await.unwrap();
        sqlx::query(
            "INSERT INTO agent_runs(id,company_id,external_system,status,meta)
            VALUES($1,$2,'operator-chat','running',jsonb_build_object('thread_id',$3::text))",
        )
        .bind(run)
        .bind(company)
        .bind(thread.to_string())
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query("INSERT INTO company_tool_cycle_journal_heads(company_id,run_id,cycle_session_id,cycle_turn,next_sequence)
            VALUES($1,$2,'queue-test',0,0)")
            .bind(company).bind(run).execute(&mut *tx).await.unwrap();
        // Queue recovery inspects only the durable dispatch marker, never its
        // private ciphertext. The fixture occupies one valid journal sequence.
        sqlx::query("INSERT INTO company_tool_cycle_checkpoints(company_id,run_id,cycle_session_id,cycle_turn,sequence,
            record_kind,record_digest,encrypted_record) VALUES($1,$2,'queue-test',0,0,
            'provider_dispatch_intent',repeat('a',64),'enc:v2:queue-test')")
            .bind(company).bind(run).execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
        (run, input)
    }

    async fn assert_original_retained_and_receipted(
        pool: &PgPool,
        company: Uuid,
        run: Uuid,
        input: Uuid,
    ) {
        let original: (String, Option<Uuid>) =
            sqlx::query_as("SELECT state,claim_run_id FROM agent_chat_inputs WHERE id=$1")
                .bind(input)
                .fetch_one(pool)
                .await
                .unwrap();
        assert_eq!(
            original,
            ("claimed".into(), Some(run)),
            "a dispatched input must never be implicitly replayed"
        );
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1
            AND action='agent_chat_input_reconciliation_required' AND subject_id=$2
            AND payload->>'reason'='provider_dispatch_outcome_requires_reconciliation'",
        )
        .bind(company)
        .bind(run.to_string())
        .fetch_one(pool)
        .await
        .unwrap();
        assert_eq!(
            receipts, 1,
            "releasing the terminal thread must preserve reconciliation evidence"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn terminal_dispatched_release_allows_fresh_input_without_replaying_old_input(
        pool: PgPool,
    ) {
        let (company, thread) = seed(&pool).await;
        let (run, input) = seed_dispatched_turn(&pool, company, thread).await;
        sqlx::query("UPDATE agent_runs SET status='error',finished_at=now() WHERE id=$1")
            .bind(run)
            .execute(&pool)
            .await
            .unwrap();
        release(&pool, company, thread, run).await.unwrap();
        release(&pool, company, thread, run).await.unwrap();
        let (fresh, inputs) = enqueue_and_claim(
            &pool,
            company,
            thread,
            Uuid::new_v4(),
            "owner",
            "fresh",
            "fresh-request",
        )
        .await
        .unwrap();
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].id, fresh);
        assert_original_retained_and_receipted(&pool, company, run, input).await;
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn expired_terminal_dispatched_claim_releases_only_thread_ownership(pool: PgPool) {
        let (company, thread) = seed(&pool).await;
        let (run, input) = seed_dispatched_turn(&pool, company, thread).await;
        sqlx::query("UPDATE agent_runs SET status='error',finished_at=now() WHERE id=$1")
            .bind(run)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("UPDATE agent_chat_turn_claims SET expires_at=now()-interval '1 second' WHERE run_id=$1")
            .bind(run).execute(&pool).await.unwrap();
        let (fresh, inputs) = enqueue_and_claim(
            &pool,
            company,
            thread,
            Uuid::new_v4(),
            "owner",
            "fresh",
            "fresh-request",
        )
        .await
        .unwrap();
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].id, fresh);
        assert_original_retained_and_receipted(&pool, company, run, input).await;
    }

    #[test]
    fn input_kinds_are_closed_and_explicit() {
        assert!(validate_kind("user").is_ok());
        assert!(validate_kind("tool").is_ok());
        assert!(validate_kind("webhook").is_ok());
        assert!(validate_kind("timer").is_ok());
        assert!(validate_kind("context").is_ok());
        assert!(validate_kind("assistant").is_err());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn failed_reply_publication_rolls_back_run_and_input_settlement(pool: PgPool) {
        let (company, thread) = seed(&pool).await;
        let run = Uuid::new_v4();
        enqueue_and_claim(&pool, company, thread, run, "owner", "message", "request")
            .await
            .unwrap();
        sqlx::query("INSERT INTO agent_runs(id,company_id,external_system,status,meta) VALUES($1,$2,'operator-chat','running','{}')")
            .bind(run).bind(company).execute(&pool).await.unwrap();
        sqlx::query("ALTER TABLE chat_thread_messages ADD CONSTRAINT test_reject_reply CHECK (role <> 'assistant')")
            .execute(&pool).await.unwrap();
        assert!(settle(&pool, company, thread, run, "reply").await.is_err());
        let status: String =
            sqlx::query_scalar("SELECT status FROM agent_runs WHERE company_id=$1 AND id=$2")
                .bind(company)
                .bind(run)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            status, "running",
            "a missing durable response cannot publish terminal success"
        );
        let count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM chat_thread_messages WHERE thread_id=$1")
                .bind(thread)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(count, 0, "partial transcript projection must roll back");
        sqlx::query("ALTER TABLE chat_thread_messages DROP CONSTRAINT test_reject_reply")
            .execute(&pool)
            .await
            .unwrap();
        settle(&pool, company, thread, run, "reply").await.unwrap();
        let status: String =
            sqlx::query_scalar("SELECT status FROM agent_runs WHERE company_id=$1 AND id=$2")
                .bind(company)
                .bind(run)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            status, "success",
            "reply, consumed input and terminal run must commit together"
        );
        assert!(matches!(
            settle(&pool, company, thread, run, "reply").await,
            Err(QueueError::Database(_))
        ));
    }
}
