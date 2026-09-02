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
}

impl std::fmt::Display for QueueError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Database(error) => write!(f, "database error: {error}"),
            Self::Conflict(message) | Self::Invalid(message) => f.write_str(message),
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

    let mut tx = pool.begin().await?;
    let thread_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM chat_threads WHERE id=$1 AND company_id=$2)",
    )
    .bind(thread_id)
    .bind(company_id)
    .fetch_one(&mut *tx)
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
    .fetch_optional(&mut *tx)
    .await?;

    let Some(input_id) = inserted else {
        let existing: Option<(Uuid, Uuid, String, String)> = sqlx::query_as(
            "SELECT id, thread_id, kind, content FROM agent_chat_inputs
             WHERE company_id=$1 AND idempotency_key=$2",
        )
        .bind(company_id)
        .bind(idempotency_key)
        .fetch_optional(&mut *tx)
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
        tx.commit().await?;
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
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE chat_threads SET updated_at=now() WHERE id=$1 AND company_id=$2")
        .bind(thread_id)
        .bind(company_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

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
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT id FROM chat_threads WHERE id=$1 AND company_id=$2 FOR UPDATE")
        .bind(thread_id)
        .bind(company_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(QueueError::Invalid("chat thread not found for company"))?;

    let expired_runs: Vec<Uuid> = sqlx::query_scalar(
        "DELETE FROM agent_chat_turn_claims
         WHERE company_id=$1 AND thread_id=$2 AND expires_at <= now()
         RETURNING run_id",
    )
    .bind(company_id)
    .bind(thread_id)
    .fetch_all(&mut *tx)
    .await?;
    for expired_run in expired_runs {
        sqlx::query(
            "UPDATE agent_chat_inputs
                SET state='pending', claim_run_id=NULL, claimed_at=NULL
              WHERE company_id=$1 AND thread_id=$2 AND claim_run_id=$3 AND state='claimed'",
        )
        .bind(company_id)
        .bind(thread_id)
        .bind(expired_run)
        .execute(&mut *tx)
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
    .execute(&mut *tx)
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
         ORDER BY created_at ASC, id ASC
         LIMIT $3
         FOR UPDATE",
    )
    .bind(company_id)
    .bind(thread_id)
    .bind(MAX_INPUTS_PER_RESPONSE)
    .fetch_all(&mut *tx)
    .await?;
    if inputs.is_empty() {
        sqlx::query(
            "DELETE FROM agent_chat_turn_claims WHERE company_id=$1 AND thread_id=$2 AND run_id=$3",
        )
        .bind(company_id)
        .bind(thread_id)
        .bind(run_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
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
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(inputs)
}

pub async fn release(
    pool: &PgPool,
    company_id: Uuid,
    thread_id: Uuid,
    run_id: Uuid,
) -> Result<(), QueueError> {
    let mut tx = pool.begin().await?;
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

/// Mark a claimed batch consumed and project it into the existing thread
/// history. The legacy transcript has only user/assistant roles; the durable
/// queue retains the original input kind separately.
pub async fn settle(
    pool: &PgPool,
    company_id: Uuid,
    thread_id: Uuid,
    run_id: Uuid,
) -> Result<(), QueueError> {
    let mut tx = pool.begin().await?;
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
    use super::validate_kind;

    #[test]
    fn input_kinds_are_closed_and_explicit() {
        assert!(validate_kind("user").is_ok());
        assert!(validate_kind("tool").is_ok());
        assert!(validate_kind("webhook").is_ok());
        assert!(validate_kind("timer").is_ok());
        assert!(validate_kind("context").is_ok());
        assert!(validate_kind("assistant").is_err());
    }
}
