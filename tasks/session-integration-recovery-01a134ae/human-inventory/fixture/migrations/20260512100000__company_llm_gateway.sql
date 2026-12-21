-- Company OS model gateway: quotas, BYO OpenRouter keys (via company_credentials), audit events.

CREATE TABLE IF NOT EXISTS company_llm_gateway_policy (
    company_id                      UUID PRIMARY KEY REFERENCES companies(id) ON DELETE CASCADE,
    openrouter_key_mode             TEXT NOT NULL DEFAULT 'platform'
        CHECK (openrouter_key_mode IN ('platform', 'byo')),
    llm_kill_switch                 BOOLEAN NOT NULL DEFAULT false,
    daily_spend_cap_usd             NUMERIC(18, 6),
    monthly_spend_cap_usd           NUMERIC(18, 6),
    max_concurrent_runs             INT,
    max_thread_turns                INT,
    max_completion_tokens_per_run   INT,
    updated_at                      TIMESTAMPTZ NOT NULL DEFAULT now()
);

COMMENT ON TABLE company_llm_gateway_policy IS
    'Per-company LLM gateway: platform vs BYO OpenRouter key (vault), kill switch, and optional spend/turn caps. NULL caps fall back to server env defaults.';

CREATE TABLE IF NOT EXISTS llm_gateway_events (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    thread_id           UUID,
    task_id             UUID REFERENCES tasks(id) ON DELETE SET NULL,
    run_id              UUID NOT NULL,
    provider            TEXT NOT NULL DEFAULT 'openrouter',
    model               TEXT NOT NULL,
    prompt_tokens       INT NOT NULL DEFAULT 0,
    completion_tokens   INT NOT NULL DEFAULT 0,
    total_tokens        INT NOT NULL DEFAULT 0,
    cost_usd            NUMERIC(18, 8),
    latency_ms          BIGINT NOT NULL DEFAULT 0,
    key_mode            TEXT NOT NULL DEFAULT 'platform',
    api_token_sha256    TEXT,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_llm_gateway_events_company_time
    ON llm_gateway_events (company_id, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_llm_gateway_events_thread
    ON llm_gateway_events (thread_id, created_at DESC);

COMMENT ON TABLE llm_gateway_events IS
    'One row per upstream LLM completion routed through the Company OS gateway (agent-chat, execute-worker).';
