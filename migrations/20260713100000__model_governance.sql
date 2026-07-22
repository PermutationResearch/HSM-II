-- Model governance: the swap-parity gate (Choice) and cost-aware selection
-- (Cost). Both hang off the company's own eval scores — its definition of
-- "good" — so a model is never adopted that regresses evals, and the cheapest
-- model that clears the quality bar can be recommended. Eval scores are the
-- portable "veteran" capability; models are interchangeable beneath it.

-- Attribute eval runs to the model under test. `candidate` historically meant a
-- harness/prompt config version, not a model; this lets a run be scored per model.
ALTER TABLE company_eval_runs ADD COLUMN IF NOT EXISTS model_id TEXT;
CREATE INDEX IF NOT EXISTS idx_company_eval_runs_model
    ON company_eval_runs(company_id, model_id, created_at DESC)
    WHERE model_id IS NOT NULL;

-- The company's currently-adopted model. This is the whole point of "Choice":
-- the record of what the company runs on is a ledger row, model-independent, and
-- only ever written through the parity gate.
CREATE TABLE IF NOT EXISTS company_active_model (
    company_id        UUID PRIMARY KEY REFERENCES companies(id) ON DELETE CASCADE,
    model_id          TEXT NOT NULL,
    adopted_by        TEXT,
    adopted_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    parity_verdict_id UUID,
    forced            BOOLEAN NOT NULL DEFAULT false
);

-- Every swap-parity evaluation: candidate vs baseline on the company's evals.
CREATE TABLE IF NOT EXISTS model_parity_verdicts (
    id               UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id       UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    candidate_model  TEXT NOT NULL,
    baseline_model   TEXT,
    candidate_score  DOUBLE PRECISION,
    baseline_score   DOUBLE PRECISION,
    tolerance        DOUBLE PRECISION NOT NULL,
    blocked          BOOLEAN NOT NULL,
    reason           TEXT NOT NULL,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS idx_model_parity_company
    ON model_parity_verdicts(company_id, created_at DESC);

-- Prospective per-model price ($ per 1M tokens). Seeded with common OpenRouter
-- models as a cold-start fallback; realized cost per model is also queryable from
-- llm_gateway_events(model, cost_usd, total_tokens) and can refresh these rows.
CREATE TABLE IF NOT EXISTS model_pricing (
    model_id             TEXT PRIMARY KEY,
    provider             TEXT,
    input_cost_per_mtok  NUMERIC(12,4) NOT NULL,
    output_cost_per_mtok NUMERIC(12,4) NOT NULL,
    updated_at           TIMESTAMPTZ NOT NULL DEFAULT now()
);

INSERT INTO model_pricing (model_id, provider, input_cost_per_mtok, output_cost_per_mtok) VALUES
    ('openai/gpt-4o',                        'openrouter', 2.50, 10.00),
    ('openai/gpt-4o-mini',                   'openrouter', 0.15,  0.60),
    ('anthropic/claude-3.5-sonnet',          'openrouter', 3.00, 15.00),
    ('anthropic/claude-3.5-haiku',           'openrouter', 0.80,  4.00),
    ('meta-llama/llama-3.3-70b-instruct',    'openrouter', 0.12,  0.30),
    ('google/gemini-2.0-flash-001',          'openrouter', 0.10,  0.40),
    ('deepseek/deepseek-chat',               'openrouter', 0.14,  0.28)
ON CONFLICT (model_id) DO NOTHING;
