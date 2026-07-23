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

use super::code_mode_driver::{DispatchDecision, DispatchReceipt, DispatchReceipts};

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
        let reason_code = matches!(receipt.decision, DispatchDecision::RefusedByPolicy { .. })
            .then_some("capability_denied");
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
            // Stable code only: arbitrary policy strings may echo secrets.
            "reason_code": reason_code,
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

    fn receipt(tool: &str, decision: DispatchDecision) -> DispatchReceipt {
        DispatchReceipt {
            session_id: "session-1".to_owned(),
            cell_id: 1,
            call_id: 7,
            tool_name: tool.to_owned(),
            decision,
        }
    }

    #[sqlx::test(migrations = "./migrations")]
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
                reason: "bash is outside the run authority capability set".to_owned(),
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
        assert!(read.1["reason_code"].is_null());

        // A denial must stand out in the governance timeline.
        let bash = by_tool("bash").await;
        assert_eq!(bash.0, "warning");
        assert_eq!(bash.1["outcome"], "refused_by_policy");
        assert_eq!(bash.1["reason_code"], "capability_denied");
        assert_eq!(bash.1["call_id"], 7);
    }

    #[sqlx::test(migrations = "./migrations")]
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

    #[sqlx::test(migrations = "./migrations")]
    async fn call_arguments_are_never_persisted(pool: PgPool) {
        // A refused call's arguments are exactly where a pasted secret would
        // be; the receipt records the decision, not the payload.
        let company_id = company(&pool).await;
        let sink = GovernanceDispatchReceipts::new(pool.clone(), company_id);
        sink.write(&receipt(
            "bash",
            DispatchDecision::RefusedByPolicy {
                reason: "denied because token=TOP_SECRET".to_owned(),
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
