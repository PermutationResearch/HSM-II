//! Governance projection for code-mode dispatch evidence (bead
//! `hsm-nanocodex-governed-code-mode-b5l`).
//!
//! [`super::code_mode_driver`] decides and records what happened to every
//! nested tool call a cell attempted; this is the durable half that puts those
//! decisions into the canonical `governance_events` store, the same table the
//! lease, hashline and annotation surfaces receipt into.
//!
//! Two deliberate choices:
//!
//! - **A refusal is a `warning`, an execution is `info`.** An operator scanning
//!   the governance timeline should see "this cell tried to call `bash` and was
//!   denied" stand out; a permitted tool call is routine.
//! - **Arguments are never persisted.** The receipt records WHICH tool was
//!   attempted and what the governed layer decided, not the payload — the same
//!   discipline the annotation receipt uses for comment bodies. A refused call's
//!   arguments are exactly the kind of thing that may carry a pasted secret.

use anyhow::Result;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use super::code_mode_driver::{
    CodeModeCheckpoint, CodeModeCheckpoints, DispatchDecision, DispatchLatencySample,
    DispatchReceipt, DispatchReceipts,
};

/// Task/run-bound explicit state, stored in the canonical task event journal.
/// The transport's UUID is deliberately absent: a replacement sandbox for
/// the same admitted run must recover the same state and monotonic cell ids.
pub struct TaskCodeModeCheckpoints {
    pool: PgPool,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
}

impl TaskCodeModeCheckpoints {
    pub fn new(
        pool: PgPool,
        company_id: Uuid,
        task_id: Uuid,
        run_id: Uuid,
    ) -> Result<Self, String> {
        if company_id.is_nil() || task_id.is_nil() || run_id.is_nil() {
            return Err("code-mode checkpoints require admitted company/task/run identity".into());
        }
        Ok(Self {
            pool,
            company_id,
            task_id,
            run_id,
        })
    }

    fn decode(&self, payload: Option<serde_json::Value>) -> Result<CodeModeCheckpoint, String> {
        let Some(payload) = payload else {
            return Ok(CodeModeCheckpoint::default());
        };
        if payload.get("schema").and_then(serde_json::Value::as_str)
            != Some("hsm.company_os.code_mode_checkpoint.v1")
        {
            return Err("unsupported code-mode checkpoint schema".into());
        }
        let state = payload
            .get("state")
            .ok_or("code-mode checkpoint state missing")?;
        if payload
            .get("stateDigest")
            .and_then(serde_json::Value::as_str)
            != Some(hsm_api_contract::canonical_input_digest(state).as_str())
        {
            return Err("code-mode checkpoint digest mismatch".into());
        }
        let checkpoint: CodeModeCheckpoint =
            serde_json::from_value(state.clone()).map_err(|error| error.to_string())?;
        checkpoint.validate()?;
        Ok(checkpoint)
    }
}

#[async_trait::async_trait]
impl CodeModeCheckpoints for TaskCodeModeCheckpoints {
    async fn load(&self) -> Result<CodeModeCheckpoint, String> {
        let payload = sqlx::query_scalar::<_, serde_json::Value>(
            "SELECT payload FROM task_events WHERE company_id=$1 AND task_id=$2
             AND event_type='code_mode_checkpoint' AND payload->>'runId'=$3 ORDER BY seq DESC LIMIT 1",
        ).bind(self.company_id).bind(self.task_id).bind(self.run_id.to_string())
            .fetch_optional(&self.pool).await.map_err(|error| error.to_string())?;
        self.decode(payload)
    }

    async fn save(
        &self,
        expected_revision: u64,
        checkpoint: &CodeModeCheckpoint,
    ) -> Result<(), String> {
        let outcome = async {
        checkpoint.validate()?;
        if expected_revision.checked_add(1) != Some(checkpoint.revision) {
            return Err("code-mode checkpoint must advance one revision".into());
        }
        let mut tx = self.pool.begin().await.map_err(|error| error.to_string())?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 112))")
            .bind(format!("{}:{}:{}", self.company_id, self.task_id, self.run_id))
            .execute(&mut *tx).await.map_err(|error| error.to_string())?;
        let payload = sqlx::query_scalar::<_, serde_json::Value>(
            "SELECT payload FROM task_events WHERE company_id=$1 AND task_id=$2
             AND event_type='code_mode_checkpoint' AND payload->>'runId'=$3 ORDER BY seq DESC LIMIT 1",
        ).bind(self.company_id).bind(self.task_id).bind(self.run_id.to_string())
            .fetch_optional(&mut *tx).await.map_err(|error| error.to_string())?;
        let previous = self.decode(payload)?;
        if previous.revision != expected_revision {
            return Err("code-mode checkpoint changed in another session; reconstruction required".into());
        }
        let valid_transition = match (previous.active_cell, checkpoint.active_cell) {
            (None, Some(cell)) => cell == previous.next_cell_id
                && checkpoint.next_cell_id == cell + 1 && checkpoint.stored == previous.stored,
            (Some(_), None) => checkpoint.next_cell_id == previous.next_cell_id,
            _ => false,
        };
        if !valid_transition {
            return Err("invalid code-mode cell checkpoint transition".into());
        }
        let state = serde_json::to_value(checkpoint).map_err(|error| error.to_string())?;
        super::execution_log::append_tx(&mut tx, self.task_id, self.company_id,
            "code_mode_checkpoint", "code_mode", json!({
                "schema": "hsm.company_os.code_mode_checkpoint.v1", "runId": self.run_id,
                "stateDigest": hsm_api_contract::canonical_input_digest(&state), "state": state,
            })).await.map_err(|error| error.to_string())?;
        tx.commit().await.map_err(|error| error.to_string())
        }.await;
        if let Err(error) = &outcome {
            // This runs after the CAS transaction has dropped/rolled back.
            // Receipt failure cannot convert the refusal into permission.
            if let Err(receipt_error) = super::execution_log::append(
                &self.pool,
                self.task_id,
                self.company_id,
                "dispatch_refused",
                "code_mode",
                json!({
                    "reason": "tool_dispatch_refused", "code": "code_mode_checkpoint_refused",
                    "run_id": self.run_id, "detail": crate::harness::redact_secrets(error),
                }),
            )
            .await
            {
                tracing::warn!(%receipt_error, "code-mode checkpoint refusal receipt unavailable");
            }
        }
        outcome
    }
}

/// Persists code-mode dispatch decisions for one company.
pub struct GovernanceDispatchReceipts {
    pool: PgPool,
    company_id: Uuid,
}

impl GovernanceDispatchReceipts {
    #[must_use]
    pub fn new(pool: PgPool, company_id: Uuid) -> Self {
        Self { pool, company_id }
    }

    /// Stable wire name + severity for one decision.
    fn classify(decision: &DispatchDecision) -> (&'static str, &'static str) {
        match decision {
            DispatchDecision::Admitted => ("admitted", "info"),
            DispatchDecision::Executed { success: true } => ("executed", "info"),
            DispatchDecision::Executed { success: false } => ("executed_failed", "info"),
            DispatchDecision::ToolSearch { .. } => ("tool_search", "info"),
            DispatchDecision::RefusedByPolicy { .. } => ("refused_by_policy", "warning"),
            DispatchDecision::RefusedNotActivated => ("refused_not_activated", "warning"),
            DispatchDecision::RefusedNoTransport => ("refused_no_transport", "warning"),
            DispatchDecision::TransportFailed => ("transport_failed", "warning"),
            DispatchDecision::UnknownTool => ("unknown_tool", "warning"),
            DispatchDecision::InvalidArguments => ("invalid_arguments", "warning"),
        }
    }

    /// Writes one receipt. The trait path propagates the same failure so the
    /// driver can refuse a call whose durable admission is unavailable.
    ///
    /// # Errors
    ///
    /// Database failures.
    pub async fn write(&self, receipt: &DispatchReceipt) -> Result<()> {
        let (outcome, severity) = Self::classify(&receipt.decision);
        let decision = &receipt.tool_policy;
        let tool_policy = json!({
            "schema": decision.schema,
            "disposition": decision.disposition,
            "evidence": decision.decisive_evidence().into_iter().map(|evidence| json!({
                "source": evidence.source,
                "reason_code": evidence.reason_code,
                "approval_request_id": evidence.approval_request_id,
            })).collect::<Vec<_>>(),
        });
        let reason_code = tool_policy
            .get("evidence")
            .and_then(|evidence| evidence.get(0))
            .and_then(|evidence| evidence.get("reason_code"))
            .and_then(serde_json::Value::as_str);
        sqlx::query(
            "INSERT INTO governance_events
                 (company_id, actor, action, subject_type, subject_id, payload, severity)
             VALUES ($1, $2, 'code_mode_dispatch', 'code_mode_cell', $3, $4, $5)",
        )
        .bind(self.company_id)
        .bind(&receipt.session_id)
        .bind(receipt.cell_id.to_string())
        .bind(sqlx::types::Json(json!({
            "session_id": receipt.session_id,
            "cell_id": receipt.cell_id,
            "call_id": receipt.call_id,
            "tool": receipt.tool_name,
            "outcome": outcome,
            "dispatch_success": match &receipt.decision {
                DispatchDecision::ToolSearch { success } | DispatchDecision::Executed { success } => Some(*success),
                _ => None,
            },
            "execution_outcome": receipt.execution_outcome,
            "cleanup": receipt.cleanup,
            // Stable code only: arbitrary policy strings may echo secrets.
            "reason_code": reason_code,
            "tool_policy": tool_policy,
        })))
        .bind(severity)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

#[async_trait::async_trait]
impl DispatchReceipts for GovernanceDispatchReceipts {
    async fn record(&self, receipt: DispatchReceipt) -> Result<(), String> {
        self.write(&receipt)
            .await
            .map_err(|error| error.to_string())
    }

    async fn record_latency(&self, sample: DispatchLatencySample) -> Result<(), String> {
        sqlx::query(
            "INSERT INTO governance_events
                 (company_id, actor, action, subject_type, subject_id, payload, severity)
             VALUES ($1, $2, 'code_mode_latency_pair', 'code_mode_call', $3, $4, 'info')",
        )
        .bind(self.company_id)
        .bind(&sample.session_id)
        .bind(format!(
            "{}:{}:{}",
            sample.session_id, sample.cell_id, sample.call_id
        ))
        .bind(sqlx::types::Json(json!({
            "schema": "hsm.company_os.code_mode_latency_pair.v1",
            "tool": sample.tool_name,
            "cell_id": sample.cell_id,
            "call_id": sample.call_id,
            "baseline_ns": sample.baseline_ns,
            "instrumented_ns": sample.instrumented_ns,
            "method": "same_call_underlying_span_vs_governed_dispatch_through_completion_receipt",
        })))
        .execute(&self.pool)
        .await
        .map_err(|error| error.to_string())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn company(pool: &PgPool) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
               VALUES ($1, 'Code Mode Co', '/tmp/code-mode', '{}')
               RETURNING id"#,
        )
        .bind(format!("code-mode-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn explicit_state_checkpoints_persist_and_refuse_stale_session_claims(pool: PgPool) {
        let company_id = company(&pool).await;
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Checkpoint task',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let run_id = Uuid::new_v4();
        let sink = TaskCodeModeCheckpoints::new(pool.clone(), company_id, task_id, run_id).unwrap();
        let mut started = sink.load().await.unwrap();
        started.revision = 1;
        started.next_cell_id = 2;
        started.active_cell = Some(1);
        sink.save(0, &started).await.unwrap();
        let mut settled = started.clone();
        settled.revision = 2;
        settled.active_cell = None;
        settled.stored.insert("answer".into(), json!(42));
        sink.save(1, &settled).await.unwrap();
        let replacement =
            TaskCodeModeCheckpoints::new(pool.clone(), company_id, task_id, run_id).unwrap();
        assert_eq!(replacement.load().await.unwrap(), settled);
        assert!(replacement
            .save(0, &started)
            .await
            .unwrap_err()
            .contains("another session"));
        let refusals: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM task_events WHERE task_id=$1
            AND event_type='dispatch_refused' AND payload->>'code'='code_mode_checkpoint_refused'",
        )
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(refusals, 1);
        let other_run =
            TaskCodeModeCheckpoints::new(pool, company_id, task_id, Uuid::new_v4()).unwrap();
        assert_eq!(
            other_run.load().await.unwrap(),
            CodeModeCheckpoint::default()
        );
    }

    fn receipt(tool: &str, decision: DispatchDecision) -> DispatchReceipt {
        let tool_policy = match &decision {
            DispatchDecision::RefusedByPolicy { decision } => decision.clone(),
            _ => hsm_agent_tools::ToolPolicyDecision::allow(
                "test.code_mode",
                "test_allowed",
                "the test admitted this dispatch",
            ),
        };
        let (execution_outcome, cleanup) = match &decision {
            DispatchDecision::Executed { success } => (
                Some(if *success {
                    hsm_agent_tools::ToolOutcome::Succeeded
                } else {
                    hsm_agent_tools::ToolOutcome::Failed
                }),
                Some(hsm_agent_tools::CleanupStatus::Unspecified),
            ),
            DispatchDecision::TransportFailed => (
                Some(hsm_agent_tools::ToolOutcome::Unknown),
                Some(hsm_agent_tools::CleanupStatus::Unspecified),
            ),
            _ => (None, None),
        };
        DispatchReceipt {
            session_id: "session-1".to_owned(),
            cell_id: 1,
            call_id: 7,
            tool_name: tool.to_owned(),
            tool_policy,
            decision,
            execution_outcome,
            cleanup,
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn refusals_are_warnings_and_executions_are_info(pool: PgPool) {
        let company_id = company(&pool).await;
        let sink = GovernanceDispatchReceipts::new(pool.clone(), company_id);

        sink.write(&receipt(
            "read",
            DispatchDecision::Executed { success: true },
        ))
        .await
        .unwrap();
        sink.write(&receipt(
            "bash",
            DispatchDecision::RefusedByPolicy {
                decision: hsm_agent_tools::ToolPolicyDecision::deny(
                    "test.policy",
                    "outside_run_authority",
                    "bash is outside the run authority capability set",
                ),
            },
        ))
        .await
        .unwrap();

        // NOTE: governance_events.id is a random UUID, so ORDER BY id is NOT
        // insertion order — select each row by its own tool name instead.
        let by_tool = |tool: &str| {
            let pool = pool.clone();
            let tool = tool.to_owned();
            async move {
                sqlx::query_as::<_, (String, serde_json::Value)>(
                    "SELECT severity, payload FROM governance_events
                     WHERE company_id = $1 AND action = 'code_mode_dispatch'
                       AND payload->>'tool' = $2",
                )
                .bind(company_id)
                .bind(tool)
                .fetch_one(&pool)
                .await
                .unwrap()
            }
        };

        let read = by_tool("read").await;
        assert_eq!(read.0, "info");
        assert_eq!(read.1["outcome"], "executed");
        assert_eq!(read.1["execution_outcome"]["status"], "succeeded");
        assert_eq!(read.1["cleanup"], "unspecified");
        assert_eq!(read.1["tool_policy"]["disposition"], "allow");
        assert_eq!(read.1["reason_code"], "test_allowed");

        // A denial must stand out in the governance timeline.
        let bash = by_tool("bash").await;
        assert_eq!(bash.0, "warning");
        assert_eq!(bash.1["outcome"], "refused_by_policy");
        assert_eq!(bash.1["reason_code"], "outside_run_authority");
        assert_eq!(bash.1["call_id"], 7);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn every_refusal_variant_projects_a_distinct_warning(pool: PgPool) {
        let company_id = company(&pool).await;
        let sink = GovernanceDispatchReceipts::new(pool.clone(), company_id);
        for decision in [
            DispatchDecision::RefusedNotActivated,
            DispatchDecision::RefusedNoTransport,
            DispatchDecision::UnknownTool,
            DispatchDecision::InvalidArguments,
        ] {
            sink.write(&receipt("mcp__x__y", decision)).await.unwrap();
        }
        // governance_events.id is a random UUID (no insertion order), so
        // assert the SET of outcomes, not a sequence.
        let mut outcomes: Vec<String> = sqlx::query_scalar(
            "SELECT payload->>'outcome' FROM governance_events
             WHERE company_id = $1 AND action = 'code_mode_dispatch' AND severity = 'warning'",
        )
        .bind(company_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        outcomes.sort();
        assert_eq!(
            outcomes,
            vec![
                "invalid_arguments",
                "refused_no_transport",
                "refused_not_activated",
                "unknown_tool"
            ]
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn call_arguments_are_never_persisted(pool: PgPool) {
        // A refused call's arguments are exactly where a pasted secret would
        // be; the receipt records the decision, not the payload.
        let company_id = company(&pool).await;
        let sink = GovernanceDispatchReceipts::new(pool.clone(), company_id);
        sink.write(&receipt(
            "bash",
            DispatchDecision::RefusedByPolicy {
                decision: hsm_agent_tools::ToolPolicyDecision::deny(
                    "test.policy",
                    "secret_shaped_refusal",
                    "denied because token=TOP_SECRET",
                ),
            },
        ))
        .await
        .unwrap();
        let payload: serde_json::Value = sqlx::query_scalar(
            "SELECT payload FROM governance_events
             WHERE company_id = $1 AND action = 'code_mode_dispatch'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let keys: Vec<&str> = payload
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert!(
            !keys.contains(&"input") && !keys.contains(&"arguments"),
            "receipt must not carry call arguments: {keys:?}"
        );
        assert!(
            !payload.to_string().contains("TOP_SECRET"),
            "arbitrary policy reasons must not be persisted: {payload}"
        );
    }
}
