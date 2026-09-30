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

/// Platform ceiling for an agent that carries no positive monthly budget and
/// whose company sets no default: $250.00, deliberately equal to the model
/// gateway's `PLATFORM_DEFAULT_MONTHLY_SPEND_CAP_USD` so one agent can never be
/// allowed more than the whole company's gateway ceiling.
pub(crate) const PLATFORM_DEFAULT_AGENT_MONTHLY_BUDGET_CENTS: i32 = 25_000;
/// Operator override for the platform default (cents). Consulted after the
/// company's own `company_llm_gateway_policy.agent_default_monthly_budget_cents`.
pub(crate) const AGENT_DEFAULT_MONTHLY_BUDGET_ENV: &str = "HSM_AGENT_DEFAULT_MONTHLY_BUDGET_CENTS";

/// Where an agent's effective monthly cap came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AgentCapSource {
    /// `company_agents.budget_monthly_cents` was positive.
    Agent,
    /// `company_llm_gateway_policy.agent_default_monthly_budget_cents`.
    CompanyPolicy,
    /// `HSM_AGENT_DEFAULT_MONTHLY_BUDGET_CENTS`.
    Environment,
    /// [`PLATFORM_DEFAULT_AGENT_MONTHLY_BUDGET_CENTS`].
    PlatformDefault,
}

impl AgentCapSource {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Agent => "agent",
            Self::CompanyPolicy => "company_policy",
            Self::Environment => "environment",
            Self::PlatformDefault => "platform_default",
        }
    }
}

/// A monthly spend ceiling that is always finite and positive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EffectiveAgentCap {
    pub(crate) cents: i64,
    pub(crate) source: AgentCapSource,
}

/// Pure resolution order: the agent's own positive budget, then the company
/// default, then the environment default, then the platform default.
///
/// A NULL, zero, or negative value at any layer is "unset" and falls through,
/// never "unbounded": a non-positive number is not a ceiling (the same rule the
/// model gateway applies in `resolve_ceiling`), and refusing all work is the
/// kill switch's job, not a budget value's.
pub(crate) fn resolve_agent_monthly_cap(
    explicit: Option<i32>,
    company_default: Option<i32>,
    env_default: Option<i32>,
) -> EffectiveAgentCap {
    let positive = |value: Option<i32>| value.filter(|cents| *cents > 0).map(i64::from);
    if let Some(cents) = positive(explicit) {
        return EffectiveAgentCap {
            cents,
            source: AgentCapSource::Agent,
        };
    }
    if let Some(cents) = positive(company_default) {
        return EffectiveAgentCap {
            cents,
            source: AgentCapSource::CompanyPolicy,
        };
    }
    if let Some(cents) = positive(env_default) {
        return EffectiveAgentCap {
            cents,
            source: AgentCapSource::Environment,
        };
    }
    EffectiveAgentCap {
        cents: i64::from(PLATFORM_DEFAULT_AGENT_MONTHLY_BUDGET_CENTS),
        source: AgentCapSource::PlatformDefault,
    }
}

fn env_default_agent_budget_cents() -> Option<i32> {
    std::env::var(AGENT_DEFAULT_MONTHLY_BUDGET_ENV)
        .ok()
        .and_then(|value| value.trim().parse::<i32>().ok())
}

async fn company_default_agent_budget_cents(
    connection: &mut PgConnection,
    company_id: Uuid,
) -> Result<Option<i32>, sqlx::Error> {
    sqlx::query_scalar::<_, Option<i32>>(
        "SELECT agent_default_monthly_budget_cents
           FROM company_llm_gateway_policy WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_optional(&mut *connection)
    .await
    .map(Option::flatten)
}

async fn effective_cap_connection(
    connection: &mut PgConnection,
    company_id: Uuid,
    explicit: Option<i32>,
) -> Result<EffectiveAgentCap, sqlx::Error> {
    // The explicit budget wins outright; only consult the company default when
    // it is needed, so the common path costs no extra query.
    let company_default = if explicit.is_some_and(|cents| cents > 0) {
        None
    } else {
        company_default_agent_budget_cents(connection, company_id).await?
    };
    Ok(resolve_agent_monthly_cap(
        explicit,
        company_default,
        env_default_agent_budget_cents(),
    ))
}

/// The monthly cap every reader must enforce for `agent`. A database error is
/// returned, never converted to "no cap": callers fail closed.
pub(crate) async fn effective_agent_monthly_cap_cents(
    pool: &PgPool,
    company_id: Uuid,
    agent: &ResolvedSpendAgent,
) -> Result<EffectiveAgentCap, sqlx::Error> {
    let mut connection = pool.acquire().await?;
    effective_cap_connection(&mut connection, company_id, agent.budget_monthly_cents).await
}

/// The cap an agent with no positive budget of its own inherits in this
/// company, for reporting surfaces that list many agents at once.
pub(crate) async fn company_default_agent_monthly_cap(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<EffectiveAgentCap, sqlx::Error> {
    let mut connection = pool.acquire().await?;
    effective_cap_connection(&mut connection, company_id, None).await
}

/// Transaction form of [`effective_agent_monthly_cap_cents`].
pub(crate) async fn effective_agent_monthly_cap_cents_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    agent: &ResolvedSpendAgent,
) -> Result<EffectiveAgentCap, sqlx::Error> {
    effective_cap_connection(&mut *tx, company_id, agent.budget_monthly_cents).await
}

/// For callers that hold only the agent's raw `budget_monthly_cents` column
/// (for example a claim-principal projection) rather than a resolved agent.
pub(crate) async fn effective_monthly_cap_for_budget_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    explicit_budget_monthly_cents: Option<i32>,
) -> Result<EffectiveAgentCap, sqlx::Error> {
    effective_cap_connection(&mut *tx, company_id, explicit_budget_monthly_cents).await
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_positive_budget_wins_over_every_default() {
        let cap = resolve_agent_monthly_cap(Some(500), Some(9_000), Some(8_000));
        assert_eq!(
            cap,
            EffectiveAgentCap {
                cents: 500,
                source: AgentCapSource::Agent
            }
        );
    }

    #[test]
    fn null_budget_inherits_company_then_env_then_platform_default() {
        assert_eq!(
            resolve_agent_monthly_cap(None, Some(9_000), Some(8_000)),
            EffectiveAgentCap {
                cents: 9_000,
                source: AgentCapSource::CompanyPolicy
            }
        );
        assert_eq!(
            resolve_agent_monthly_cap(None, None, Some(8_000)),
            EffectiveAgentCap {
                cents: 8_000,
                source: AgentCapSource::Environment
            }
        );
        assert_eq!(
            resolve_agent_monthly_cap(None, None, None),
            EffectiveAgentCap {
                cents: i64::from(PLATFORM_DEFAULT_AGENT_MONTHLY_BUDGET_CENTS),
                source: AgentCapSource::PlatformDefault
            }
        );
    }

    #[test]
    fn non_positive_values_are_unset_never_unbounded() {
        for unset in [Some(0), Some(-1), None] {
            let cap = resolve_agent_monthly_cap(unset, unset, unset);
            assert_eq!(cap.source, AgentCapSource::PlatformDefault);
            assert!(cap.cents > 0, "the effective cap must always be finite");
        }
        assert_eq!(
            resolve_agent_monthly_cap(Some(0), Some(700), None).cents,
            700,
            "an explicit zero inherits the company default instead of disabling the cap"
        );
    }
}
