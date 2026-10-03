//! Governed model escalation (bead `hsm-runtime-parity-sagent-5pxt.7`).
//!
//! An agent may ask for a stronger model or effort mid-run. The run's
//! HostModelBinding is immutable (P0 contract), so escalation never mutates
//! the live run. It is two-phase:
//!
//! 1. [`request_escalation_tx`] runs the swap-parity gate for the candidate
//!    against the run's current effective model. A candidate that fails
//!    parity is recorded as `refused` with a receipt and forks nothing. A
//!    passing candidate is recorded as `pending` with a receipt.
//! 2. [`fork_pending_escalation`] runs when the run reaches a terminal
//!    workflow frame with a bound checkpoint: the pending request becomes a
//!    successor fork with two branches — the incumbent binding and the
//!    escalated binding — through the existing successor-fork machinery.
//!    Winner selection stays with the run-fork tooling.
//!
//! A run that has no terminal workflow frame yet cannot fork; the request
//! stays `pending` and `fork_pending_escalation` reports that plainly rather
//! than queueing an effect nobody can observe.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Transaction, types::Json as SqlxJson};
use uuid::Uuid;

use super::host_model_binding::{HOST_MODEL_BINDING_META_KEY, HostModelBinding};

pub const ESCALATION_SCHEMA: &str = "hsm.company_os.model_escalation.v1";
pub const ESCALATION_PREPARED_ACTION: &str = "model_escalation.prepared";
pub const ESCALATION_REFUSED_ACTION: &str = "model_escalation.refused";
pub const ESCALATION_FORKED_ACTION: &str = "model_escalation.forked";

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum EscalationState {
    Pending,
    Forked,
    Refused,
    Superseded,
}

impl EscalationState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Forked => "forked",
            Self::Refused => "refused",
            Self::Superseded => "superseded",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        Some(match raw {
            "pending" => Self::Pending,
            "forked" => Self::Forked,
            "refused" => Self::Refused,
            "superseded" => Self::Superseded,
            _ => return None,
        })
    }
}

/// What the requester asks for. `effort` is advisory metadata carried into
/// the escalated branch's budget scope; parity is judged on the model.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EscalationCandidate {
    pub provider: Option<String>,
    pub model: String,
    pub effort: Option<String>,
}

impl EscalationCandidate {
    pub fn validate(&self) -> Result<(), String> {
        let model = self.model.trim();
        if model.is_empty() || model.len() > 256 || model.chars().any(char::is_control) {
            return Err("candidate model must be 1..=256 printable bytes".into());
        }
        if let Some(provider) = self.provider.as_deref() {
            let provider = provider.trim();
            if provider.is_empty() || provider.len() > 128 {
                return Err("candidate provider must be 1..=128 bytes".into());
            }
        }
        if let Some(effort) = self.effort.as_deref() {
            if !matches!(effort, "low" | "medium" | "high" | "max") {
                return Err("candidate effort must be one of low, medium, high, max".into());
            }
        }
        Ok(())
    }

    /// `sha256:<hex>` over provider/model/effort: the per-run idempotency key.
    #[must_use]
    pub fn digest(&self) -> String {
        let mut hasher = Sha256::new();
        hasher.update(self.provider.as_deref().unwrap_or("").trim().as_bytes());
        hasher.update([0]);
        hasher.update(self.model.trim().as_bytes());
        hasher.update([0]);
        hasher.update(self.effort.as_deref().unwrap_or("").as_bytes());
        format!("sha256:{:x}", hasher.finalize())
    }
}

#[derive(Clone, Debug, Serialize, sqlx::FromRow)]
pub struct EscalationRow {
    pub id: Uuid,
    pub company_id: Uuid,
    pub run_id: Uuid,
    pub candidate_digest: String,
    pub candidate_provider: Option<String>,
    pub candidate_model: String,
    pub candidate_effort: Option<String>,
    pub baseline_model: Option<String>,
    pub parity_verdict: SqlxJson<Value>,
    pub state: EscalationState,
    pub requested_by: String,
    pub reason: Option<String>,
    pub fork_id: Option<Uuid>,
    pub receipt_event_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Outcome of a request: the row plus whether this call created it.
#[derive(Clone, Debug, Serialize)]
pub struct EscalationOutcome {
    pub escalation: EscalationRow,
    pub fresh: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum EscalationError {
    #[error("{0}")]
    Invalid(String),
    #[error("run {0} does not belong to the company")]
    RunNotFound(Uuid),
    #[error("run has no immutable host model binding to escalate from")]
    BindingMissing,
    #[error("model escalation database error: {0}")]
    Database(#[from] sqlx::Error),
}

async fn insert_receipt_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    action: &str,
    run_id: Uuid,
    payload: Value,
) -> Result<Uuid, sqlx::Error> {
    super::system_receipts::insert_tx(
        tx,
        company_id,
        actor,
        action,
        "agent_run",
        &run_id.to_string(),
        payload,
        "info",
    )
    .await
}

async fn run_binding_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
) -> Result<HostModelBinding, EscalationError> {
    let meta: Option<SqlxJson<Value>> =
        sqlx::query_scalar("SELECT meta FROM agent_runs WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(run_id)
            .fetch_optional(&mut **tx)
            .await?;
    let Some(meta) = meta else {
        return Err(EscalationError::RunNotFound(run_id));
    };
    let Some(value) = meta.0.get(HOST_MODEL_BINDING_META_KEY) else {
        return Err(EscalationError::BindingMissing);
    };
    HostModelBinding::parse(value, None).map_err(EscalationError::Invalid)
}

/// Phase 1: judge the candidate and record the request. Idempotent per
/// `(run, candidate)`: a repeat returns the existing row with `fresh: false`
/// and writes no second receipt.
pub async fn request_escalation_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    candidate: &EscalationCandidate,
    requested_by: &str,
    reason: Option<&str>,
) -> Result<EscalationOutcome, EscalationError> {
    candidate.validate().map_err(EscalationError::Invalid)?;
    let requested_by = requested_by.trim();
    if requested_by.is_empty() || requested_by.len() > 256 {
        return Err(EscalationError::Invalid(
            "requested_by must be 1..=256 bytes".into(),
        ));
    }
    let reason = reason
        .map(str::trim)
        .filter(|reason| !reason.is_empty())
        .map(|reason| reason.chars().take(4096).collect::<String>());
    let digest = candidate.digest();
    if let Some(existing) = sqlx::query_as::<_, EscalationRow>(
        "SELECT * FROM company_os_model_escalations WHERE company_id=$1 AND run_id=$2 AND candidate_digest=$3",
    )
    .bind(company_id)
    .bind(run_id)
    .bind(&digest)
    .fetch_optional(&mut **tx)
    .await?
    {
        return Ok(EscalationOutcome {
            escalation: existing,
            fresh: false,
        });
    }

    let incumbent = run_binding_tx(tx, company_id, run_id).await?;
    let baseline = incumbent.effective_model.clone();
    let verdict = super::model_governance::evaluate_swap_parity_tx(
        tx,
        company_id,
        candidate.model.trim(),
        Some(baseline.as_str()),
        super::model_governance::parity_tolerance(),
    )
    .await?;
    let verdict_json = json!({
        "verdict_id": verdict.verdict_id,
        "blocked": verdict.blocked,
        "candidate_score": verdict.candidate_score,
        "baseline_score": verdict.baseline_score,
        "reason": verdict.reason,
    });
    let (state, action) = if verdict.blocked {
        (EscalationState::Refused, ESCALATION_REFUSED_ACTION)
    } else {
        (EscalationState::Pending, ESCALATION_PREPARED_ACTION)
    };
    let id = Uuid::new_v4();
    let receipt = insert_receipt_tx(
        tx,
        company_id,
        requested_by,
        action,
        run_id,
        json!({
            "schema": ESCALATION_SCHEMA,
            "escalation_id": id,
            "candidate": candidate,
            "candidate_digest": digest,
            "incumbent": {
                "provider": incumbent.provider,
                "effective_model": incumbent.effective_model,
                "source": incumbent.source,
            },
            "parity": verdict_json,
            "state": state,
            "reason": reason,
            "live_binding_unchanged": true,
            "takes_effect": "successor_fork_at_next_terminal_frame",
        }),
    )
    .await?;
    let row = sqlx::query_as::<_, EscalationRow>(
        r#"INSERT INTO company_os_model_escalations
             (id, company_id, run_id, candidate_digest, candidate_provider, candidate_model,
              candidate_effort, baseline_model, parity_verdict, state, requested_by, reason,
              receipt_event_id)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13)
           RETURNING *"#,
    )
    .bind(id)
    .bind(company_id)
    .bind(run_id)
    .bind(&digest)
    .bind(candidate.provider.as_deref().map(str::trim))
    .bind(candidate.model.trim())
    .bind(candidate.effort.as_deref())
    .bind(&baseline)
    .bind(SqlxJson(verdict_json))
    .bind(state.as_str())
    .bind(requested_by)
    .bind(reason)
    .bind(receipt)
    .fetch_one(&mut **tx)
    .await?;
    Ok(EscalationOutcome {
        escalation: row,
        fresh: true,
    })
}

/// The pending escalation for a run, if any (at most one is honored: the
/// oldest pending; later ones are superseded when it forks).
pub async fn pending_for_run(
    pool: &PgPool,
    company_id: Uuid,
    run_id: Uuid,
) -> Result<Option<EscalationRow>, EscalationError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let row = sqlx::query_as::<_, EscalationRow>(
        "SELECT * FROM company_os_model_escalations WHERE company_id=$1 AND run_id=$2 AND state='pending' ORDER BY created_at LIMIT 1",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(row)
}

/// Why a pending escalation could not fork yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum ForkBlocker {
    /// The run has no terminal workflow frame with a bound checkpoint.
    NoFrameBoundary,
    /// No pending escalation exists for the run.
    NothingPending,
}

/// Result of phase 2.
#[derive(Clone, Debug, Serialize)]
pub enum ForkOutcome {
    Forked {
        escalation: EscalationRow,
        fork_id: Uuid,
        incumbent_branch_id: Uuid,
        escalated_branch_id: Uuid,
        superseded: u64,
    },
    Blocked(ForkBlocker),
}

#[derive(sqlx::FromRow)]
struct TerminalFrameRow {
    frame_id: Uuid,
    checkpoint_id: Uuid,
}

/// Phase 2: at a terminal frame boundary, turn the run's pending escalation
/// into a two-branch successor fork (incumbent, escalated). The fork is
/// prepared through the existing successor machinery; this function then
/// settles the escalation row and receipts the fork in its own transaction.
pub async fn fork_pending_escalation(
    pool: &PgPool,
    company_id: Uuid,
    run_id: Uuid,
    actor: &str,
) -> Result<ForkOutcome, EscalationError> {
    let Some(pending) = pending_for_run(pool, company_id, run_id).await? else {
        return Ok(ForkOutcome::Blocked(ForkBlocker::NothingPending));
    };
    let boundary = {
        let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
        let row = sqlx::query_as::<_, TerminalFrameRow>(
            r#"SELECT frame.id AS frame_id, checkpoint.id AS checkpoint_id
               FROM company_workflow_frames frame
               JOIN company_workflow_frame_checkpoints checkpoint
                 ON checkpoint.company_id=frame.company_id AND checkpoint.frame_id=frame.id
               WHERE frame.company_id=$1 AND frame.workflow_run_id=$2
                 AND frame.status IN ('succeeded','failed','cancelled','skipped','interrupted')
                 AND frame.end_event_seq IS NOT NULL
               ORDER BY frame.node_order DESC, frame.id DESC
               LIMIT 1"#,
        )
        .bind(company_id)
        .bind(run_id)
        .fetch_optional(&mut *tx)
        .await?;
        tx.commit().await?;
        row
    };
    let Some(boundary) = boundary else {
        return Ok(ForkOutcome::Blocked(ForkBlocker::NoFrameBoundary));
    };

    let branches = vec![
        super::run_fork::ForkBranchSpec {
            label: format!(
                "incumbent:{}",
                pending.baseline_model.as_deref().unwrap_or("current")
            ),
            workspace_slug: "incumbent".into(),
            budget_scope: "escalation:incumbent".into(),
        },
        super::run_fork::ForkBranchSpec {
            label: format!(
                "escalated:{}{}",
                pending.candidate_model,
                pending
                    .candidate_effort
                    .as_deref()
                    .map(|effort| format!("@{effort}"))
                    .unwrap_or_default()
            ),
            workspace_slug: "escalated".into(),
            budget_scope: "escalation:escalated".into(),
        },
    ];
    let prepared = super::run_fork_execution::prepare_successor_fork(
        pool,
        company_id,
        run_id,
        boundary.frame_id,
        boundary.checkpoint_id,
        actor,
        &branches,
    )
    .await
    .map_err(EscalationError::Invalid)?;
    let fork_id = prepared.fork.fork_id;
    let (incumbent_branch_id, escalated_branch_id) = match prepared.fork.branch_ids.as_slice() {
        [incumbent, escalated, ..] => (*incumbent, *escalated),
        _ => {
            return Err(EscalationError::Invalid(
                "successor fork returned fewer than two branches".into(),
            ));
        }
    };

    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let receipt = insert_receipt_tx(
        &mut tx,
        company_id,
        actor,
        ESCALATION_FORKED_ACTION,
        run_id,
        json!({
            "schema": ESCALATION_SCHEMA,
            "escalation_id": pending.id,
            "candidate_digest": pending.candidate_digest,
            "fork_id": fork_id,
            "incumbent_branch_id": incumbent_branch_id,
            "escalated_branch_id": escalated_branch_id,
            "source_frame_id": boundary.frame_id,
            "source_checkpoint_id": boundary.checkpoint_id,
            "live_binding_unchanged": true,
            "winner_selection": "run_fork_tooling",
        }),
    )
    .await?;
    let escalation = sqlx::query_as::<_, EscalationRow>(
        r#"UPDATE company_os_model_escalations
              SET state='forked', fork_id=$3, receipt_event_id=$4, updated_at=clock_timestamp()
            WHERE company_id=$1 AND id=$2 AND state='pending'
            RETURNING *"#,
    )
    .bind(company_id)
    .bind(pending.id)
    .bind(fork_id)
    .bind(receipt)
    .fetch_one(&mut *tx)
    .await?;
    let superseded = sqlx::query(
        "UPDATE company_os_model_escalations SET state='superseded', updated_at=clock_timestamp()
          WHERE company_id=$1 AND run_id=$2 AND state='pending'",
    )
    .bind(company_id)
    .bind(run_id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    tx.commit().await?;
    Ok(ForkOutcome::Forked {
        escalation,
        fork_id,
        incumbent_branch_id,
        escalated_branch_id,
        superseded,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar("INSERT INTO companies (slug, display_name) VALUES ($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .expect("company")
    }

    async fn seed_eval(pool: &PgPool, company_id: Uuid, model_id: &str, score: f64) {
        sqlx::query(
            r#"INSERT INTO company_eval_runs
               (company_id, candidate, model_id, n_tasks, mean_score, pass_threshold, passed, summary, finished_at, dataset_content_hash, model_source)
               VALUES ($1, $2, $2, 5, $3, 0.75, $4, '{"note":"seed"}'::jsonb, now(), company_eval_dataset_content_hash($1), 'parity_probe')"#,
        )
        .bind(company_id)
        .bind(model_id)
        .bind(score)
        .bind(score >= 0.75)
        .execute(pool)
        .await
        .expect("eval");
    }

    async fn seed_run(pool: &PgPool, company_id: Uuid, model: &str) -> Uuid {
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Escalate me','in_progress',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("task");
        let meta = json!({
            "task_lifecycle_authority": "none",
            HOST_MODEL_BINDING_META_KEY: {
                "schema": "hsm.company_os.host_model_binding.v1",
                "provider": "claude",
                "model": model,
                "effective_model": model,
                "requested_model": model,
                "source": "claude_host",
                "attestation": {"authority": "claude", "reference": "sha256:seed"},
                "fallback_policy": "deny"
            }
        });
        sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,status,external_system,meta) VALUES($1,$2,'running','claude',$3) RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .bind(SqlxJson(meta))
        .fetch_one(pool)
        .await
        .expect("run")
    }

    async fn receipts(pool: &PgPool, company_id: Uuid, run_id: Uuid) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT action FROM governance_events WHERE company_id=$1 AND subject_type='agent_run' AND subject_id=$2 AND action LIKE 'model_escalation.%' ORDER BY created_at, id",
        )
        .bind(company_id)
        .bind(run_id.to_string())
        .fetch_all(pool)
        .await
        .expect("receipts")
    }

    async fn run_binding_model(pool: &PgPool, company_id: Uuid, run_id: Uuid) -> String {
        let meta: SqlxJson<Value> =
            sqlx::query_scalar("SELECT meta FROM agent_runs WHERE company_id=$1 AND id=$2")
                .bind(company_id)
                .bind(run_id)
                .fetch_one(pool)
                .await
                .expect("meta");
        meta.0[HOST_MODEL_BINDING_META_KEY]["effective_model"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    fn candidate(model: &str) -> EscalationCandidate {
        EscalationCandidate {
            provider: Some("openrouter".into()),
            model: model.into(),
            effort: Some("high".into()),
        }
    }

    #[test]
    fn candidate_digest_is_stable_and_validation_is_strict() {
        let a = candidate("anthropic/claude-opus-5");
        assert_eq!(a.digest(), candidate("anthropic/claude-opus-5").digest());
        assert_ne!(
            a.digest(),
            EscalationCandidate {
                effort: Some("low".into()),
                ..a.clone()
            }
            .digest()
        );
        assert!(a.validate().is_ok());
        assert!(candidate("").validate().is_err());
        assert!(
            EscalationCandidate {
                effort: Some("extreme".into()),
                ..a
            }
            .validate()
            .is_err()
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_candidate_that_fails_swap_parity_is_refused_with_a_receipt_and_no_fork(
        pool: PgPool,
    ) {
        let company_id = seed_company(&pool, "escalation-refused").await;
        seed_eval(&pool, company_id, "openai/gpt-4o", 0.90).await;
        let run_id = seed_run(&pool, company_id, "openai/gpt-4o").await;

        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, company_id)
            .await
            .unwrap();
        let outcome = request_escalation_tx(
            &mut tx,
            company_id,
            run_id,
            &candidate("meta-llama/llama-3.3-70b-instruct"),
            "agent:worker",
            Some("task looks hard"),
        )
        .await
        .expect("request records a verdict");
        tx.commit().await.unwrap();
        assert!(outcome.fresh);
        assert_eq!(
            outcome.escalation.state,
            EscalationState::Refused,
            "no eval evidence fails closed"
        );
        assert_eq!(
            receipts(&pool, company_id, run_id).await,
            vec![ESCALATION_REFUSED_ACTION.to_owned()]
        );
        assert!(
            pending_for_run(&pool, company_id, run_id)
                .await
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            fork_pending_escalation(&pool, company_id, run_id, "operator")
                .await
                .unwrap(),
            ForkOutcome::Blocked(ForkBlocker::NothingPending)
        ));
        assert_eq!(
            run_binding_model(&pool, company_id, run_id).await,
            "openai/gpt-4o"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_passing_candidate_is_pending_idempotent_and_leaves_the_live_binding_unchanged(
        pool: PgPool,
    ) {
        let company_id = seed_company(&pool, "escalation-pending").await;
        seed_eval(&pool, company_id, "openai/gpt-4o", 0.88).await;
        seed_eval(&pool, company_id, "anthropic/claude-opus-5", 0.90).await;
        let run_id = seed_run(&pool, company_id, "openai/gpt-4o").await;

        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, company_id)
            .await
            .unwrap();
        let first = request_escalation_tx(
            &mut tx,
            company_id,
            run_id,
            &candidate("anthropic/claude-opus-5"),
            "agent:worker",
            None,
        )
        .await
        .expect("request");
        let again = request_escalation_tx(
            &mut tx,
            company_id,
            run_id,
            &candidate("anthropic/claude-opus-5"),
            "agent:worker",
            None,
        )
        .await
        .expect("replayed request");
        tx.commit().await.unwrap();
        assert!(first.fresh);
        assert!(!again.fresh, "same run and candidate replays the row");
        assert_eq!(again.escalation.id, first.escalation.id);
        assert_eq!(first.escalation.state, EscalationState::Pending);
        assert_eq!(
            first.escalation.baseline_model.as_deref(),
            Some("openai/gpt-4o")
        );
        assert_eq!(
            receipts(&pool, company_id, run_id).await,
            vec![ESCALATION_PREPARED_ACTION.to_owned()],
            "one receipt for two calls"
        );
        assert_eq!(
            run_binding_model(&pool, company_id, run_id).await,
            "openai/gpt-4o",
            "the live run's binding never changes"
        );
        // No workflow frame has completed: the escalation waits, explicitly.
        assert!(matches!(
            fork_pending_escalation(&pool, company_id, run_id, "operator")
                .await
                .unwrap(),
            ForkOutcome::Blocked(ForkBlocker::NoFrameBoundary)
        ));
        assert_eq!(
            pending_for_run(&pool, company_id, run_id)
                .await
                .unwrap()
                .map(|row| row.state),
            Some(EscalationState::Pending)
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn an_unbound_or_foreign_run_cannot_escalate(pool: PgPool) {
        let company_id = seed_company(&pool, "escalation-unbound").await;
        let other = seed_company(&pool, "escalation-other").await;
        seed_eval(&pool, company_id, "openai/gpt-4o", 0.90).await;
        let run_id = seed_run(&pool, company_id, "openai/gpt-4o").await;
        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, other)
            .await
            .unwrap();
        let foreign = request_escalation_tx(
            &mut tx,
            other,
            run_id,
            &candidate("openai/gpt-4o"),
            "intruder",
            None,
        )
        .await;
        assert!(matches!(foreign, Err(EscalationError::RunNotFound(_))));
        drop(tx);
        assert!(receipts(&pool, company_id, run_id).await.is_empty());
    }
}
