//! Immutable company-agent identity helpers for the spend ledger.
//!
//! `spend_events.agent_ref` is retained as a display/reporting snapshot. Hard
//! budget authority is always `company_agent_id`; current-month text-only rows
//! are unresolved evidence and therefore fail closed instead of being guessed.

use sqlx::{PgConnection, PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

#[derive(Clone, Debug)]
pub(crate) struct ResolvedSpendAgent {
    pub(crate) id: Uuid,
    pub(crate) name: String,
    pub(crate) role: String,
    pub(crate) budget_monthly_cents: Option<i32>,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct MonthlyAgentSpend {
    pub(crate) spend_cents: i64,
    pub(crate) unresolved_events: i64,
    pub(crate) unresolved_cents: i64,
}

pub(crate) async fn resolve_active_spend_agent(
    pool: &PgPool,
    company_id: Uuid,
    agent_ref: &str,
) -> Result<Option<ResolvedSpendAgent>, sqlx::Error> {
    let mut connection = pool.acquire().await?;
    resolve_active_spend_agent_connection(&mut connection, company_id, agent_ref).await
}

pub(crate) async fn resolve_active_spend_agent_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    agent_ref: &str,
) -> Result<Option<ResolvedSpendAgent>, sqlx::Error> {
    resolve_active_spend_agent_connection(&mut *tx, company_id, agent_ref).await
}

async fn resolve_active_spend_agent_connection(
    connection: &mut PgConnection,
    company_id: Uuid,
    agent_ref: &str,
) -> Result<Option<ResolvedSpendAgent>, sqlx::Error> {
    let requested = agent_ref.trim();
    if requested.is_empty() {
        return Ok(None);
    }
    let name_rows = sqlx::query(
        r#"SELECT id,name,role,budget_monthly_cents
           FROM company_agents
           WHERE company_id=$1 AND lower(name)=lower($2) AND status='active'
           ORDER BY CASE WHEN name=$2 THEN 0 ELSE 1 END,id"#,
    )
    .bind(company_id)
    .bind(requested)
    .fetch_all(&mut *connection)
    .await?;
    let name_row = match name_rows.as_slice() {
        [] => None,
        [only] => Some(only),
        [exact, ..] if exact.get::<String, _>("name") == requested => Some(exact),
        _ => return Ok(None),
    };
    let id_row = match Uuid::parse_str(requested) {
        Ok(id) => {
            sqlx::query(
                r#"SELECT id,name,role,budget_monthly_cents
               FROM company_agents
               WHERE company_id=$1 AND id=$2 AND status='active'"#,
            )
            .bind(company_id)
            .bind(id)
            .fetch_optional(&mut *connection)
            .await?
        }
        Err(_) => None,
    };
    let row = match (name_row, id_row.as_ref()) {
        (Some(by_name), Some(by_id))
            if by_name.get::<Uuid, _>("id") != by_id.get::<Uuid, _>("id") =>
        {
            return Ok(None);
        }
        (Some(by_name), _) => by_name,
        (None, Some(by_id)) => by_id,
        (None, None) => return Ok(None),
    };
    Ok(Some(ResolvedSpendAgent {
        id: row.get("id"),
        name: row.get("name"),
        role: row.get("role"),
        budget_monthly_cents: row.get("budget_monthly_cents"),
    }))
}

const MONTHLY_AGENT_SPEND_SQL: &str = r#"
    SELECT COALESCE(round(sum(amount) FILTER (
               WHERE company_agent_id=$2
           )*100),0)::bigint AS spend_cents,
           count(*) FILTER (
               WHERE company_agent_id IS NULL
                 AND agent_ref IS NOT NULL AND btrim(agent_ref)<>''
           )::bigint AS unresolved_events,
           COALESCE(round(sum(amount) FILTER (
               WHERE company_agent_id IS NULL
                 AND agent_ref IS NOT NULL AND btrim(agent_ref)<>''
           )*100),0)::bigint AS unresolved_cents
      FROM spend_events
     WHERE company_id=$1
       AND created_at>=date_trunc('month',now())"#;

fn spend_from_row(row: sqlx::postgres::PgRow) -> MonthlyAgentSpend {
    MonthlyAgentSpend {
        spend_cents: row.get("spend_cents"),
        unresolved_events: row.get("unresolved_events"),
        unresolved_cents: row.get("unresolved_cents"),
    }
}

pub(crate) async fn monthly_agent_spend(
    pool: &PgPool,
    company_id: Uuid,
    company_agent_id: Uuid,
) -> Result<MonthlyAgentSpend, sqlx::Error> {
    sqlx::query(MONTHLY_AGENT_SPEND_SQL)
        .bind(company_id)
        .bind(company_agent_id)
        .fetch_one(pool)
        .await
        .map(spend_from_row)
}

pub(crate) async fn monthly_agent_spend_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    company_agent_id: Uuid,
) -> Result<MonthlyAgentSpend, sqlx::Error> {
    sqlx::query(MONTHLY_AGENT_SPEND_SQL)
        .bind(company_id)
        .bind(company_agent_id)
        .fetch_one(&mut **tx)
        .await
        .map(spend_from_row)
}
