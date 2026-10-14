use async_trait::async_trait;
use hsm_agent_cli::{acp::AcpRefusalFact, AcpRefusalRecorder};
use serde_json::json;
use sqlx::{types::Json as SqlxJson, PgPool};
use uuid::Uuid;

/// Company OS-owned durable adapter for refusal facts emitted by the pure ACP
/// state machine. The ACP transport never receives a database handle directly;
/// the embedding host injects this adapter after establishing ledger authority.
#[derive(Clone)]
pub struct PostgresAcpRefusalRecorder {
    pool: PgPool,
}

impl std::fmt::Debug for PostgresAcpRefusalRecorder {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PostgresAcpRefusalRecorder")
            .field("pool", &"<company-os-postgres>")
            .finish()
    }
}

impl PostgresAcpRefusalRecorder {
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl AcpRefusalRecorder for PostgresAcpRefusalRecorder {
    async fn record(
        &self,
        authorization: &hsm_agent_cli::acp::AcpAuthorization,
        refusal: &AcpRefusalFact,
    ) -> anyhow::Result<()> {
        let company_id = Uuid::parse_str(authorization.company_id()).map_err(|_| {
            anyhow::anyhow!("ACP refusal receipt requires a canonical company UUID")
        })?;
        let actor = authorization.principal().trim();
        if actor.is_empty() {
            anyhow::bail!("ACP refusal receipt requires a verified principal");
        }
        // The phase is derived from the typed action, not hardcoded: a
        // delegation refusal dies at admission, while a dispatch refusal
        // (missing worker, resume authority, lease loss) dies after admission.
        let phase = match refusal.action {
            "delegation_refused" => "admission",
            "acp_dispatch_refused" => "dispatch",
            other => anyhow::bail!("unsupported ACP refusal action {other}"),
        };
        if refusal.reason.is_empty() || refusal.reason.len() > 128 {
            anyhow::bail!("ACP refusal reason is empty or unbounded");
        }
        if refusal
            .session_id
            .as_ref()
            .is_some_and(|session_id| session_id.is_empty() || session_id.len() > 256)
        {
            anyhow::bail!("ACP refusal session identity is empty or unbounded");
        }
        let required_scope = refusal.required_scope.map(|scope| scope.slug());
        sqlx::query(
            r#"INSERT INTO governance_events
               (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
               VALUES($1,$2,$3,'acp_method',$4,$5,'warning','system')"#,
        )
        .bind(company_id)
        .bind(actor)
        .bind(refusal.action)
        .bind(refusal.method.slug())
        .bind(SqlxJson(json!({
            "schema": "hsm.company_os.acp_refusal.v1",
            "code": refusal.reason,
            "reason": refusal.reason,
            "phase": phase,
            "method": refusal.method.slug(),
            "required_scope": required_scope,
            "runtime_surface": "protocol_adapter",
            "session_id": refusal.session_id,
        })))
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::PostgresAcpRefusalRecorder;
    use hsm_agent_cli::{
        acp::{AcpAuthorization, AcpMethod, AcpRefusalFact, AcpScope},
        AcpRefusalRecorder,
    };
    use serde_json::Value;
    use sqlx::PgPool;
    use uuid::Uuid;

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn acp_authority_refusal_is_recorded_in_the_canonical_ledger(pool: PgPool) {
        let company_id = Uuid::new_v4();
        sqlx::query("INSERT INTO companies(id,slug,display_name) VALUES($1,$2,$3)")
            .bind(company_id)
            .bind(format!("acp-refusal-{company_id}"))
            .bind("ACP refusal test")
            .execute(&pool)
            .await
            .unwrap();
        let authorization = AcpAuthorization::verified(
            company_id.to_string(),
            "desktop-test-owner",
            std::iter::empty::<AcpScope>(),
        )
        .unwrap();
        let recorder = PostgresAcpRefusalRecorder::new(pool.clone());
        recorder
            .record(
                &authorization,
                &AcpRefusalFact {
                    method: AcpMethod::SessionNew,
                    action: "delegation_refused",
                    reason: "delegation_required",
                    required_scope: Some(AcpScope::Tasks),
                    session_id: None,
                },
            )
            .await
            .unwrap();

        let (action, subject_type, subject_id, payload): (String, String, String, Value) =
            sqlx::query_as(
                "SELECT action,subject_type,subject_id,payload
                   FROM governance_events
                  WHERE company_id=$1 AND action='delegation_refused'",
            )
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(action, "delegation_refused");
        assert_eq!(subject_type, "acp_method");
        assert_eq!(subject_id, "session/new");
        assert_eq!(payload["schema"], "hsm.company_os.acp_refusal.v1");
        assert_eq!(payload["code"], "delegation_required");
        assert_eq!(payload["phase"], "admission");
        assert_eq!(payload["required_scope"], "company_os:tasks");
        assert_eq!(payload["runtime_surface"], "protocol_adapter");
    }
}
