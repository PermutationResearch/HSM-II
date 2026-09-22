//! Private encrypted checkpoint persistence for Task 12.
//!
//! This journal is deliberately separate from `run_execution_events`: the
//! latter is an operator/Console projection while checkpoint arguments can be
//! sensitive. Only redacted metadata may leave this module.

use anyhow::{anyhow, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::{
    tool_cycle_resume::{CheckpointRecord, CycleKey},
    workspace_catalog::{decrypt_company_secret_stored_for, encrypt_credential_secret_for},
};

/// Authenticated, task-local authority for one native Company OS run's private
/// tool-cycle journal. The pool and tenant/run IDs are supplied by the worker
/// dispatcher, never inferred from process environment or tool arguments.
#[derive(Clone)]
pub struct ToolCycleJournalRunScope {
    pool: PgPool,
    company_id: Uuid,
    task_id: Option<Uuid>,
    run_id: Uuid,
    session_id: String,
    lease_generation: Option<Uuid>,
}

/// One deterministic agent-loop turn inside a [`ToolCycleJournalRunScope`].
/// This is intentionally opaque outside this module so callers cannot mix a
/// record with a different tenant, run, or session identity.
#[derive(Clone)]
pub struct ToolCycleJournalCallScope {
    run: ToolCycleJournalRunScope,
    key: CycleKey,
}

impl ToolCycleJournalRunScope {
    /// The run this journal scope is bound to.
    pub fn run_id(&self) -> Uuid {
        self.run_id
    }

    /// The company this journal scope is bound to.
    pub fn company_id(&self) -> Uuid {
        self.company_id
    }

    /// The task the run belongs to, when the run is task-bound.
    pub fn task_id(&self) -> Option<Uuid> {
        self.task_id
    }

    /// The pool this scope writes through, for sibling durable records that
    /// must land in the same database as the private tool-cycle journal.
    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    pub(crate) fn new(
        pool: PgPool,
        company_id: Uuid,
        task_id: Option<Uuid>,
        run_id: Uuid,
        session_id: impl Into<String>,
    ) -> Result<Self> {
        let session_id = session_id.into();
        if session_id.trim().is_empty() || session_id.len() > 256 {
            return Err(anyhow!(
                "private tool-cycle session identity must be 1..=256 non-blank bytes"
            ));
        }
        Ok(Self {
            pool,
            company_id,
            task_id,
            run_id,
            session_id,
            lease_generation: None,
        })
    }

    /// Bind journal writes to the currently admitted native-worker lease.
    /// Reads intentionally remain available after reclaim, but every new
    /// provider/tool boundary must still own this exact unexpired generation.
    pub fn with_lease_generation(mut self, generation: Uuid) -> Self {
        self.lease_generation = Some(generation);
        self
    }

    pub fn call(&self, turn: u64) -> ToolCycleJournalCallScope {
        ToolCycleJournalCallScope {
            run: self.clone(),
            key: CycleKey {
                session_id: self.session_id.clone(),
                turn,
            },
        }
    }
}

impl ToolCycleJournalCallScope {
    /// Authenticated Company OS company identity inherited from worker
    /// admission. Tool implementations may read it, but cannot replace it.
    #[cfg(feature = "agent-substrate")]
    pub(crate) fn company_id(&self) -> Uuid {
        self.run.company_id
    }

    /// Authenticated task identity inherited from worker admission.
    #[cfg(feature = "agent-substrate")]
    pub(crate) fn task_id(&self) -> Option<Uuid> {
        self.run.task_id
    }

    /// Authenticated run identity inherited from worker admission.
    #[cfg(feature = "agent-substrate")]
    pub(crate) fn run_id(&self) -> Uuid {
        self.run.run_id
    }

    /// Database authority bound to the same admitted Company OS run.
    #[cfg(feature = "agent-substrate")]
    pub(crate) fn pool(&self) -> &PgPool {
        &self.run.pool
    }

    pub fn key(&self) -> &CycleKey {
        &self.key
    }

    pub async fn append(&self, record: &CheckpointRecord) -> Result<StoredCheckpoint> {
        if record.key() != &self.key {
            return Err(anyhow!("private tool-cycle record escaped its bound cycle"));
        }
        append_with_lease_generation(
            &self.run.pool,
            self.run.company_id,
            self.run.run_id,
            self.run.task_id,
            self.run.lease_generation,
            record,
        )
        .await
    }

    /// Append within the host's transaction so input ownership and the exact
    /// encrypted provider request become durable at the same boundary.
    pub(crate) async fn append_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        record: &CheckpointRecord,
    ) -> Result<StoredCheckpoint> {
        if record.key() != &self.key {
            return Err(anyhow!("private tool-cycle record escaped its bound cycle"));
        }
        append_with_lease_generation_tx(
            tx,
            self.run.company_id,
            self.run.run_id,
            self.run.task_id,
            self.run.lease_generation,
            record,
        )
        .await
    }

    /// Load this exact private cycle. Decryption or identity failure is a
    /// fail-closed error at the caller's authority boundary.
    pub async fn load(&self) -> Result<Vec<StoredCheckpoint>> {
        load(
            &self.run.pool,
            self.run.company_id,
            self.run.run_id,
            &self.key,
        )
        .await
    }
}

#[cfg(test)]
pub(crate) async fn credential_env_lock_for_tests() -> tokio::sync::MutexGuard<'static, ()> {
    super::workspace_catalog::credential_env_lock().await
}

#[derive(Debug, Clone, PartialEq)]
pub struct StoredCheckpoint {
    pub sequence: i64,
    pub record: CheckpointRecord,
    pub public_metadata: Value,
}

fn context(company_id: Uuid, run_id: Uuid, key: &CycleKey, sequence: i64) -> String {
    format!(
        "company:{company_id}:tool-cycle:run:{run_id}:session:{}:turn:{}:sequence:{sequence}",
        key.session_id, key.turn
    )
}

fn record_kind(record: &CheckpointRecord) -> &'static str {
    match record {
        CheckpointRecord::UserTurn { .. } => "user_turn",
        CheckpointRecord::AssistantToolCall { .. } => "assistant_tool_call",
        CheckpointRecord::ToolClaim { .. } => "tool_claim",
        CheckpointRecord::ToolResult { .. } => "tool_result",
        CheckpointRecord::ProviderRequestStart { .. } => "provider_request_start",
        CheckpointRecord::ProviderDispatchIntent { .. } => "provider_dispatch_intent",
        CheckpointRecord::ProviderAcceptedResponse { .. } => "provider_accepted_response",
        CheckpointRecord::ProviderResumeReceipt { .. } => "provider_resume_receipt",
        CheckpointRecord::ProviderFinish { .. } => "provider_finish",
    }
}

fn digest(record: &CheckpointRecord) -> Result<String> {
    let bytes = serde_json::to_vec(record).context("serialize checkpoint record")?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn public_metadata(record: &CheckpointRecord) -> Value {
    match record {
        CheckpointRecord::UserTurn { key } => json!({"kind":"user_turn","turn":key.turn}),
        CheckpointRecord::AssistantToolCall {
            key,
            call_id,
            tool_name,
            ..
        } => json!({
            "kind":"assistant_tool_call", "turn":key.turn, "call_id":call_id,
            "tool_name":tool_name, "has_encrypted_arguments":true,
        }),
        CheckpointRecord::ToolClaim {
            key,
            call_id,
            destructive,
        } => json!({
            "kind":"tool_claim", "turn":key.turn, "call_id":call_id, "destructive":destructive,
        }),
        CheckpointRecord::ToolResult {
            key,
            call_id,
            tool_name,
            status,
            duration_ms,
            ..
        } => json!({
            "kind":"tool_result", "turn":key.turn, "call_id":call_id, "tool_name":tool_name,
            "status":status, "duration_ms":duration_ms, "has_encrypted_output":true,
        }),
        CheckpointRecord::ProviderRequestStart { key } => {
            json!({"kind":"provider_request_start","turn":key.turn})
        }
        CheckpointRecord::ProviderDispatchIntent {
            key,
            recovery_capability,
            ..
        } => json!({
            "kind":"provider_dispatch_intent",
            "turn":key.turn,
            "recovery_capability": recovery_capability,
            "has_encrypted_operation":true,
        }),
        CheckpointRecord::ProviderAcceptedResponse { key, .. } => {
            json!({"kind":"provider_accepted_response","turn":key.turn,"has_encrypted_response":true})
        }
        CheckpointRecord::ProviderResumeReceipt {
            key,
            provider_decision,
            ..
        } => json!({
            "kind":"provider_resume_receipt",
            "turn":key.turn,
            "provider_action": match provider_decision {
                super::tool_cycle_resume::ProviderResumeDecision::NoOperation => "no_operation",
                super::tool_cycle_resume::ProviderResumeDecision::ReplayAcceptedResponse { .. } => "replay_accepted_response",
                super::tool_cycle_resume::ProviderResumeDecision::RetrieveOrRetry { .. } => "retrieve_or_retry",
                super::tool_cycle_resume::ProviderResumeDecision::RequiresReconciliation => "requires_reconciliation",
            },
            "has_encrypted_receipt":true,
        }),
        CheckpointRecord::ProviderFinish { key } => {
            json!({"kind":"provider_finish","turn":key.turn})
        }
    }
}

/// Append one encrypted boundary. Duplicate exact records are idempotently
/// returned; encryption/key failures fail before any mutable execution begins.
pub async fn append(
    pool: &PgPool,
    company_id: Uuid,
    run_id: Uuid,
    task_id: Option<Uuid>,
    record: &CheckpointRecord,
) -> Result<StoredCheckpoint> {
    append_with_lease_generation(pool, company_id, run_id, task_id, None, record).await
}

async fn append_with_lease_generation(
    pool: &PgPool,
    company_id: Uuid,
    run_id: Uuid,
    task_id: Option<Uuid>,
    lease_generation: Option<Uuid>,
    record: &CheckpointRecord,
) -> Result<StoredCheckpoint> {
    let mut tx = pool.begin().await.context("begin checkpoint transaction")?;
    let stored = append_with_lease_generation_tx(
        &mut tx,
        company_id,
        run_id,
        task_id,
        lease_generation,
        record,
    )
    .await?;
    tx.commit().await.context("commit checkpoint")?;
    Ok(stored)
}

async fn append_with_lease_generation_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    task_id: Option<Uuid>,
    lease_generation: Option<Uuid>,
    record: &CheckpointRecord,
) -> Result<StoredCheckpoint> {
    let key = record.key();
    let digest = digest(record)?;
    if let Some(task_id) = task_id {
        super::execution_log::lock_dispatch_task_before_run_tx(tx, task_id, company_id)
            .await
            .context("tool_cycle_task_lock before run lease")?;
    }
    if let Some(generation) = lease_generation {
        let authoritative: Option<Uuid> = sqlx::query_scalar(
            r#"SELECT id
               FROM agent_runs
               WHERE id=$1 AND company_id=$2
                 AND external_system='hsm' AND status='running'
                 AND worker_lease_generation=$3
                 AND meta->>'dispatch_generation'=$3::text
                 AND ($4::uuid IS NULL OR task_id=$4)
                 AND worker_lease_expires_at > NOW()
               FOR UPDATE"#,
        )
        .bind(run_id)
        .bind(company_id)
        .bind(generation)
        .bind(task_id)
        .fetch_optional(&mut **tx)
        .await
        .context("verify private checkpoint lease generation")?;
        if authoritative != Some(run_id) {
            return Err(anyhow!(
                "private checkpoint refused: native worker lease generation is stale or expired"
            ));
        }
    }
    if let Some(existing) = sqlx::query_as::<_, (i64, Value)>(
        r#"SELECT sequence, public_metadata FROM company_tool_cycle_checkpoints
           WHERE company_id=$1 AND run_id=$2 AND cycle_session_id=$3 AND cycle_turn=$4 AND record_digest=$5"#,
    )
    .bind(company_id).bind(run_id).bind(&key.session_id).bind(key.turn as i64).bind(&digest)
    .fetch_optional(&mut **tx).await.context("lookup idempotent checkpoint")? {
        return Ok(StoredCheckpoint { sequence: existing.0, record: record.clone(), public_metadata: existing.1 });
    }
    let sequence: i64 = sqlx::query_scalar(
        r#"INSERT INTO company_tool_cycle_journal_heads(company_id,run_id,cycle_session_id,cycle_turn)
           VALUES($1,$2,$3,$4)
           ON CONFLICT(company_id,run_id,cycle_session_id,cycle_turn)
           DO UPDATE SET next_sequence=company_tool_cycle_journal_heads.next_sequence+1
           RETURNING next_sequence"#,
    )
    .bind(company_id).bind(run_id).bind(&key.session_id).bind(key.turn as i64)
    .fetch_one(&mut **tx).await.context("allocate checkpoint sequence")?;
    let plaintext = serde_json::to_string(record).context("serialize encrypted checkpoint")?;
    let encrypted =
        encrypt_credential_secret_for(&context(company_id, run_id, key, sequence), &plaintext)
            .map_err(|error| anyhow!("encrypt checkpoint: {error}"))?;
    if !encrypted.starts_with("enc:v2:") {
        return Err(anyhow!("checkpoint encryption must use enc:v2"));
    }
    let metadata = public_metadata(record);
    sqlx::query(
        r#"INSERT INTO company_tool_cycle_checkpoints(company_id,run_id,task_id,cycle_session_id,cycle_turn,sequence,record_kind,record_digest,public_metadata,encrypted_record)
           VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)"#,
    )
    .bind(company_id).bind(run_id).bind(task_id).bind(&key.session_id).bind(key.turn as i64)
    .bind(sequence).bind(record_kind(record)).bind(&digest).bind(&metadata).bind(&encrypted)
    .execute(&mut **tx).await.context("insert encrypted checkpoint")?;
    Ok(StoredCheckpoint {
        sequence,
        record: record.clone(),
        public_metadata: metadata,
    })
}

/// Load and decrypt a complete ordered journal. Any ciphertext, schema, or
/// identity mismatch is corruption and fails closed.
pub async fn load(
    pool: &PgPool,
    company_id: Uuid,
    run_id: Uuid,
    key: &CycleKey,
) -> Result<Vec<StoredCheckpoint>> {
    let rows: Vec<(i64, String, String, Value, String)> = sqlx::query_as(
        r#"SELECT sequence, record_kind, record_digest, public_metadata, encrypted_record
           FROM company_tool_cycle_checkpoints
           WHERE company_id=$1 AND run_id=$2 AND cycle_session_id=$3 AND cycle_turn=$4
           ORDER BY sequence ASC"#,
    )
    .bind(company_id)
    .bind(run_id)
    .bind(&key.session_id)
    .bind(key.turn as i64)
    .fetch_all(pool)
    .await
    .context("load encrypted checkpoint journal")?;
    rows.into_iter()
        .enumerate()
        .map(
            |(expected_sequence, (sequence, stored_kind, stored_digest, metadata, encrypted))| {
                if sequence != i64::try_from(expected_sequence).unwrap_or(i64::MAX) {
                    return Err(anyhow!(
                        "checkpoint sequence is not contiguous at sequence {sequence}"
                    ));
                }
                let plain = decrypt_company_secret_stored_for(
                    &context(company_id, run_id, key, sequence),
                    &encrypted,
                )
                .map_err(|error| anyhow!("decrypt checkpoint: {error}"))?;
                let record: CheckpointRecord =
                    serde_json::from_str(&plain).context("decode checkpoint record")?;
                if record.key() != key {
                    return Err(anyhow!("checkpoint cycle identity mismatch"));
                }
                let expected_kind = record_kind(&record);
                if stored_kind != expected_kind {
                    return Err(anyhow!(
                        "checkpoint record kind does not match its encrypted record"
                    ));
                }
                let expected_digest = digest(&record)?;
                if stored_digest.trim() != expected_digest {
                    return Err(anyhow!(
                        "checkpoint record digest does not match its encrypted record"
                    ));
                }
                if metadata != public_metadata(&record) {
                    return Err(anyhow!(
                        "checkpoint public metadata does not match its encrypted record"
                    ));
                }
                Ok(StoredCheckpoint {
                    sequence,
                    record,
                    public_metadata: metadata,
                })
            },
        )
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_os::workspace_catalog::credential_env_lock;

    async fn seed_run(pool: &PgPool) -> (Uuid, Uuid, Uuid) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('tool-cycle-private','Tool Cycle Private') RETURNING id",
        ).fetch_one(pool).await.unwrap();
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Private journal',1) RETURNING id",
        ).bind(company_id).fetch_one(pool).await.unwrap();
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,status) VALUES($1,$2,'running') RETURNING id",
        ).bind(company_id).bind(task_id).fetch_one(pool).await.unwrap();
        (company_id, task_id, run_id)
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn leased_checkpoint_uses_task_before_run_lock_order(pool: PgPool) {
        let _env = credential_env_lock().await;
        std::env::set_var(
            "HSM_COMPANY_CREDENTIALS_KEY",
            "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        );
        std::env::set_var("HSM_COMPANY_CREDENTIALS_KEY_ID", "tool-cycle-lock-order");
        let (company_id, task_id, run_id) = seed_run(&pool).await;
        let generation = Uuid::new_v4();
        sqlx::query(
            r#"UPDATE agent_runs
               SET external_system='hsm',
                   meta=jsonb_build_object('dispatch_generation',$2::text),
                   worker_lease_generation=$2,
                   worker_lease_expires_at=now()+interval '5 minutes',
                   worker_lease_heartbeat_at=now()
               WHERE id=$1"#,
        )
        .bind(run_id)
        .bind(generation)
        .execute(&pool)
        .await
        .unwrap();

        let mut telemetry = pool.begin().await.unwrap();
        sqlx::query("SELECT id FROM tasks WHERE id=$1 AND company_id=$2 FOR UPDATE")
            .bind(task_id)
            .bind(company_id)
            .execute(&mut *telemetry)
            .await
            .unwrap();

        let record = CheckpointRecord::ProviderFinish {
            key: CycleKey {
                session_id: "lock-order".into(),
                turn: 1,
            },
        };
        let checkpoint_pool = pool.clone();
        let checkpoint = tokio::spawn(async move {
            append_with_lease_generation(
                &checkpoint_pool,
                company_id,
                run_id,
                Some(task_id),
                Some(generation),
                &record,
            )
            .await
        });

        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            let waiting: bool = sqlx::query_scalar(
                r#"SELECT EXISTS(
                       SELECT 1 FROM pg_stat_activity
                       WHERE datname=current_database()
                         AND wait_event_type='Lock'
                         AND (query LIKE '%dispatch_receipt_task_lock%'
                              OR query LIKE '%INSERT INTO company_tool_cycle_checkpoints%')
                   )"#,
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            if waiting {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "checkpoint writer must wait on the already-owned task row"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        let status: String = sqlx::query_scalar(
            "SELECT status FROM agent_runs WHERE company_id=$1 AND task_id=$2 AND id=$3 FOR SHARE",
        )
        .bind(company_id)
        .bind(task_id)
        .bind(run_id)
        .fetch_one(&mut *telemetry)
        .await
        .expect("task-first telemetry must not deadlock with checkpoint persistence");
        assert_eq!(status, "running");
        telemetry.commit().await.unwrap();

        tokio::time::timeout(std::time::Duration::from_secs(3), checkpoint)
            .await
            .expect("checkpoint writer must finish after the task lock releases")
            .expect("checkpoint task must join")
            .expect("checkpoint append must commit");
        std::env::remove_var("HSM_COMPANY_CREDENTIALS_KEY_ID");
        std::env::remove_var("HSM_COMPANY_CREDENTIALS_KEY");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn encrypted_journal_is_idempotent_ordered_and_never_exposes_arguments(pool: PgPool) {
        let _env = credential_env_lock().await;
        std::env::set_var(
            "HSM_COMPANY_CREDENTIALS_KEY",
            "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        );
        std::env::set_var("HSM_COMPANY_CREDENTIALS_KEY_ID", "tool-cycle-test");
        let (company_id, task_id, run_id) = seed_run(&pool).await;
        let key = CycleKey {
            session_id: "session-a".into(),
            turn: 4,
        };
        let secret = "sk_live_very_secret_checkpoint_argument";
        let call = CheckpointRecord::AssistantToolCall {
            key: key.clone(),
            call_id: "call-1".into(),
            tool_name: "https_request".into(),
            arguments: json!({"authorization": format!("Bearer {secret}")}),
        };
        let first = append(&pool, company_id, run_id, Some(task_id), &call)
            .await
            .unwrap();
        let repeated = append(&pool, company_id, run_id, Some(task_id), &call)
            .await
            .unwrap();
        assert_eq!(first.sequence, 0);
        assert_eq!(repeated.sequence, 0);
        assert!(!first.public_metadata.to_string().contains(secret));
        let finish = CheckpointRecord::ProviderFinish { key: key.clone() };
        assert_eq!(
            append(&pool, company_id, run_id, Some(task_id), &finish)
                .await
                .unwrap()
                .sequence,
            1
        );
        assert_eq!(
            load(&pool, company_id, run_id, &key)
                .await
                .unwrap()
                .iter()
                .map(|row| row.record.clone())
                .collect::<Vec<_>>(),
            vec![call, finish]
        );
        let stored: (String, Value) = sqlx::query_as(
            "SELECT encrypted_record,public_metadata FROM company_tool_cycle_checkpoints WHERE company_id=$1 AND run_id=$2",
        ).bind(company_id).bind(run_id).fetch_one(&pool).await.unwrap();
        assert!(!stored.0.contains(secret));
        assert!(!stored.1.to_string().contains(secret));
        std::env::remove_var("HSM_COMPANY_CREDENTIALS_KEY_ID");
        std::env::remove_var("HSM_COMPANY_CREDENTIALS_KEY");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn encrypted_journal_rejects_tampered_digest_and_metadata(pool: PgPool) {
        let _env = credential_env_lock().await;
        std::env::set_var(
            "HSM_COMPANY_CREDENTIALS_KEY",
            "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        );
        std::env::set_var("HSM_COMPANY_CREDENTIALS_KEY_ID", "tool-cycle-integrity");
        let (company_id, task_id, run_id) = seed_run(&pool).await;
        let key = CycleKey {
            session_id: "integrity-session".into(),
            turn: 9,
        };
        let record = CheckpointRecord::ProviderFinish { key: key.clone() };
        append(&pool, company_id, run_id, Some(task_id), &record)
            .await
            .expect("append integrity fixture");

        sqlx::query(
            "ALTER TABLE company_tool_cycle_checkpoints
              DISABLE TRIGGER company_tool_cycle_checkpoints_no_update",
        )
        .execute(&pool)
        .await
        .expect("disable append-only guard for tamper fixture");
        sqlx::query(
            "UPDATE company_tool_cycle_checkpoints
                SET record_digest=repeat('f',64), public_metadata='{}'::jsonb
              WHERE company_id=$1 AND run_id=$2 AND cycle_session_id=$3 AND cycle_turn=$4",
        )
        .bind(company_id)
        .bind(run_id)
        .bind(&key.session_id)
        .bind(key.turn as i64)
        .execute(&pool)
        .await
        .expect("tamper fixture");
        sqlx::query(
            "ALTER TABLE company_tool_cycle_checkpoints
              ENABLE TRIGGER company_tool_cycle_checkpoints_no_update",
        )
        .execute(&pool)
        .await
        .expect("restore append-only guard");

        let error = load(&pool, company_id, run_id, &key)
            .await
            .expect_err("tampered checkpoint metadata must fail closed");
        let rendered = error.to_string();
        assert!(rendered.contains("digest") || rendered.contains("metadata"));
        assert!(!rendered.contains("tool-cycle-integrity"));
        std::env::remove_var("HSM_COMPANY_CREDENTIALS_KEY_ID");
        std::env::remove_var("HSM_COMPANY_CREDENTIALS_KEY");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn provider_recovery_records_keep_operation_key_and_response_private(pool: PgPool) {
        let _env = credential_env_lock().await;
        std::env::set_var(
            "HSM_COMPANY_CREDENTIALS_KEY",
            "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        );
        std::env::set_var(
            "HSM_COMPANY_CREDENTIALS_KEY_ID",
            "tool-cycle-provider-recovery",
        );
        let (company_id, task_id, run_id) = seed_run(&pool).await;
        let key = CycleKey {
            session_id: "provider-recovery-session".into(),
            turn: 5,
        };
        let provider_key = "provider-idempotency-secret-42";
        let provider_request = "private provider request payload";
        let provider_response = "provider response with private continuation content";
        let intent = CheckpointRecord::ProviderDispatchIntent {
            key: key.clone(),
            operation_id: "provider-op-42".into(),
            provider_idempotency_key: provider_key.into(),
            recovery_payload: provider_request.into(),
            recovery_capability:
                super::super::tool_cycle_resume::ProviderRecoveryCapability::IdempotencyAndRetrieval,
        };
        let accepted = CheckpointRecord::ProviderAcceptedResponse {
            key: key.clone(),
            operation_id: "provider-op-42".into(),
            response: provider_response.into(),
        };
        append(&pool, company_id, run_id, Some(task_id), &intent)
            .await
            .expect("append provider intent");
        append(&pool, company_id, run_id, Some(task_id), &accepted)
            .await
            .expect("append accepted provider response");

        let public: Value = sqlx::query_scalar(
            "SELECT jsonb_agg(public_metadata) FROM company_tool_cycle_checkpoints WHERE company_id=$1 AND run_id=$2",
        )
        .bind(company_id)
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("load redacted metadata");
        let rendered = public.to_string();
        assert!(!rendered.contains(provider_key));
        assert!(!rendered.contains(provider_request));
        assert!(!rendered.contains(provider_response));
        assert!(rendered.contains("provider_dispatch_intent"));
        assert!(rendered.contains("provider_accepted_response"));

        let recovered = load(&pool, company_id, run_id, &key)
            .await
            .expect("decrypt provider recovery records");
        assert_eq!(
            recovered
                .into_iter()
                .map(|row| row.record)
                .collect::<Vec<_>>(),
            vec![intent, accepted]
        );
        std::env::remove_var("HSM_COMPANY_CREDENTIALS_KEY_ID");
        std::env::remove_var("HSM_COMPANY_CREDENTIALS_KEY");
    }
}
