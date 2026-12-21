-- One immutable, digest-addressed guardrail contract per admitted Company OS run.
-- RuntimePolicy remains the policy writer; this table records its resolved,
-- narrowed admission result and never acts as a second mutable policy store.

CREATE TABLE agent_run_guardrail_contracts (
    run_id uuid PRIMARY KEY REFERENCES agent_runs_stored(id) ON DELETE RESTRICT,
    company_id uuid NOT NULL REFERENCES companies(id) ON DELETE RESTRICT,
    schema text NOT NULL CHECK (schema = 'hsm.company_os.effective_guardrails.v1'),
    digest text NOT NULL CHECK (digest ~ '^sha256:[0-9a-f]{64}$'),
    document jsonb NOT NULL CHECK (jsonb_typeof(document) = 'object'),
    source_refs jsonb NOT NULL CHECK (jsonb_typeof(source_refs) = 'array'),
    sealed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    UNIQUE (company_id, run_id),
    UNIQUE (company_id, digest, run_id)
);

CREATE INDEX agent_run_guardrail_contracts_company_digest_idx
    ON agent_run_guardrail_contracts(company_id, digest);

CREATE FUNCTION reject_agent_run_guardrail_contract_mutation()
RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    RAISE EXCEPTION 'agent run guardrail contracts are immutable'
        USING ERRCODE = '55000';
END;
$$;

CREATE TRIGGER agent_run_guardrail_contracts_no_update
BEFORE UPDATE ON agent_run_guardrail_contracts
FOR EACH ROW EXECUTE FUNCTION reject_agent_run_guardrail_contract_mutation();

CREATE TRIGGER agent_run_guardrail_contracts_no_delete
BEFORE DELETE ON agent_run_guardrail_contracts
FOR EACH ROW EXECUTE FUNCTION reject_agent_run_guardrail_contract_mutation();

CREATE TABLE agent_run_budget_usage (
    run_id uuid PRIMARY KEY REFERENCES agent_run_guardrail_contracts(run_id) ON DELETE RESTRICT,
    company_id uuid NOT NULL REFERENCES companies(id) ON DELETE RESTRICT,
    requests bigint NOT NULL DEFAULT 0 CHECK (requests >= 0),
    provider_attempts bigint NOT NULL DEFAULT 0 CHECK (provider_attempts >= 0),
    tool_calls bigint NOT NULL DEFAULT 0 CHECK (tool_calls >= 0),
    tokens bigint NOT NULL DEFAULT 0 CHECK (tokens >= 0),
    wall_time_ms bigint NOT NULL DEFAULT 0 CHECK (wall_time_ms >= 0),
    effort_units bigint NOT NULL DEFAULT 0 CHECK (effort_units >= 0),
    subagents bigint NOT NULL DEFAULT 0 CHECK (subagents >= 0),
    recursion_depth bigint NOT NULL DEFAULT 0 CHECK (recursion_depth >= 0),
    spend_cents bigint NOT NULL DEFAULT 0 CHECK (spend_cents >= 0),
    updated_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    UNIQUE (company_id, run_id)
);

CREATE TABLE agent_run_budget_events (
    event_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    run_id uuid NOT NULL REFERENCES agent_run_guardrail_contracts(run_id) ON DELETE RESTRICT,
    company_id uuid NOT NULL REFERENCES companies(id) ON DELETE RESTRICT,
    idempotency_key text NOT NULL CHECK (length(idempotency_key) BETWEEN 1 AND 256),
    dimension text NOT NULL CHECK (dimension IN (
        'requests','provider_attempts','tool_calls','tokens','wall_time_ms',
        'effort_units','subagents','recursion_depth','spend_cents'
    )),
    amount bigint NOT NULL CHECK (amount > 0),
    usage_after bigint NOT NULL CHECK (usage_after >= amount),
    admitted_limit bigint NOT NULL CHECK (admitted_limit >= 0),
    source text NOT NULL CHECK (length(source) BETWEEN 1 AND 256),
    contract_digest text NOT NULL CHECK (contract_digest ~ '^sha256:[0-9a-f]{64}$'),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    UNIQUE (run_id, idempotency_key)
);

CREATE INDEX agent_run_budget_events_run_created_idx
    ON agent_run_budget_events(run_id, created_at, event_id);

CREATE FUNCTION reject_agent_run_budget_event_mutation()
RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    RAISE EXCEPTION 'agent run budget events are append-only'
        USING ERRCODE = '55000';
END;
$$;

CREATE TRIGGER agent_run_budget_events_no_update
BEFORE UPDATE ON agent_run_budget_events
FOR EACH ROW EXECUTE FUNCTION reject_agent_run_budget_event_mutation();

CREATE TRIGGER agent_run_budget_events_no_delete
BEFORE DELETE ON agent_run_budget_events
FOR EACH ROW EXECUTE FUNCTION reject_agent_run_budget_event_mutation();

-- Cross-process tenant/provider/model capacity. Advisory transaction locks in
-- the application serialize admission for the exact tuple; this durable state
-- supplies expiry recovery and monotonically increasing fencing tokens.
CREATE TABLE agent_provider_capacity_fences (
    company_id uuid NOT NULL REFERENCES companies(id) ON DELETE RESTRICT,
    provider text NOT NULL CHECK (length(provider) BETWEEN 1 AND 128),
    model text NOT NULL CHECK (length(model) BETWEEN 1 AND 512),
    fencing_token bigint NOT NULL CHECK (fencing_token > 0),
    PRIMARY KEY (company_id, provider, model)
);

CREATE TABLE agent_provider_capacity_leases (
    lease_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id uuid NOT NULL REFERENCES companies(id) ON DELETE RESTRICT,
    run_id uuid NOT NULL REFERENCES agent_run_guardrail_contracts(run_id) ON DELETE RESTRICT,
    idempotency_key text NOT NULL CHECK (length(idempotency_key) BETWEEN 1 AND 256),
    provider text NOT NULL CHECK (length(provider) BETWEEN 1 AND 128),
    model text NOT NULL CHECK (length(model) BETWEEN 1 AND 512),
    holder_id text NOT NULL CHECK (length(holder_id) BETWEEN 1 AND 256),
    ttl_seconds bigint NOT NULL CHECK (ttl_seconds BETWEEN 1 AND 3600),
    fencing_token bigint NOT NULL CHECK (fencing_token > 0),
    admitted_limit bigint NOT NULL CHECK (admitted_limit > 0),
    contract_digest text NOT NULL CHECK (contract_digest ~ '^sha256:[0-9a-f]{64}$'),
    acquired_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    expires_at timestamptz NOT NULL,
    released_at timestamptz,
    CHECK (expires_at > acquired_at),
    CHECK (released_at IS NULL OR released_at >= acquired_at),
    UNIQUE (run_id, idempotency_key),
    UNIQUE (company_id, provider, model, fencing_token)
);

CREATE INDEX agent_provider_capacity_leases_active_idx
    ON agent_provider_capacity_leases(company_id, provider, model, expires_at)
    WHERE released_at IS NULL;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT ON agent_run_guardrail_contracts,
            agent_run_budget_usage, agent_run_budget_events,
            agent_provider_capacity_fences, agent_provider_capacity_leases
            TO hsm_company_runtime;
        GRANT UPDATE ON agent_run_budget_usage, agent_provider_capacity_fences,
            agent_provider_capacity_leases TO hsm_company_runtime;
        REVOKE UPDATE, DELETE ON agent_run_guardrail_contracts,
            agent_run_budget_events FROM hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON agent_run_guardrail_contracts,
            agent_run_budget_usage, agent_run_budget_events,
            agent_provider_capacity_fences, agent_provider_capacity_leases
            TO hsm_company_readonly;
    END IF;
END
$$;
