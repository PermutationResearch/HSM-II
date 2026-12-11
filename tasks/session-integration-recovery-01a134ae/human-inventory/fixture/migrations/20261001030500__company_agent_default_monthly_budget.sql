-- Company-level default monthly budget for agents that carry none of their own.
--
-- `company_agents.budget_monthly_cents` is nullable and every enforcement site
-- used to read NULL (or 0) as "no cap", so an agent created without a budget
-- could spend without limit. NULL now inherits a finite default, resolved in
-- `spend_identity::resolve_agent_monthly_cap` in this order:
--
--   1. the agent's own positive `budget_monthly_cents`
--   2. this column (per company)
--   3. HSM_AGENT_DEFAULT_MONTHLY_BUDGET_CENTS (per deployment)
--   4. the platform default, 25000 cents ($250.00), equal to the model
--      gateway's PLATFORM_DEFAULT_MONTHLY_SPEND_CAP_USD
--
-- The column is intentionally NULLable with NO column DEFAULT. A company
-- without a policy row never receives a column default, so the code-level
-- platform default is the only value that reaches every company; a column
-- DEFAULT would also rewrite existing policy rows and silently override an
-- operator's environment default. NULL here means "inherit", the same
-- convention the row's other caps use ("NULL caps fall back to server env
-- defaults").
--
-- Deliberately on company_llm_gateway_policy rather than `companies`:
-- `companies` is a projection of whole-row event snapshots, and ADD COLUMN
-- there drifts every row from its ledger. This table has no such projection,
-- no triggers, and no role DDL is needed.
ALTER TABLE company_llm_gateway_policy
    ADD COLUMN IF NOT EXISTS agent_default_monthly_budget_cents INTEGER
        CHECK (
            agent_default_monthly_budget_cents IS NULL
            OR agent_default_monthly_budget_cents BETWEEN 1 AND 1000000000
        );

COMMENT ON COLUMN company_llm_gateway_policy.agent_default_monthly_budget_cents IS
    'Default monthly spend cap in cents for agents whose budget_monthly_cents is NULL or non-positive. NULL inherits HSM_AGENT_DEFAULT_MONTHLY_BUDGET_CENTS, then the platform default (25000).';
