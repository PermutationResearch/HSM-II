-- Per-company eval packs (Productization Phase 1).
--
-- Replaces the hardcoded QUALITY_KPIS / KPIS catalogs in the console with
-- per-company, customer-authored eval tasks. Rows serialize 1:1 into the pack
-- YAML shape that scripts/meta-harness/pack_loader.py already validates and
-- scripts/meta-harness/meta_harness.py already runs — no scorer-engine change.
--
-- CONTAMINATION GUARD: `scorer` is constrained at the schema layer to the exact
-- validated set in pack_loader.VALID_SCORERS. A bad/free-form metric cannot even
-- be persisted. This is deliberate — the whole session's lesson is that an
-- untrustworthy scorer produces convincing-but-wrong results at scale.
--
-- INVARIANT: ck_company_eval_packs_scorer MUST mirror
-- scripts/meta-harness/pack_loader.py:VALID_SCORERS. If a scorer is added there,
-- a follow-up migration must extend this CHECK. They are one contract in two
-- places by necessity (Python validator + Postgres enforcement).

CREATE TABLE IF NOT EXISTS company_eval_packs (
    id          UUID         PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id  UUID         NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    label       TEXT         NOT NULL,                       -- stable task key, e.g. 'triage-incidents'
    persona     TEXT         NOT NULL,                       -- validated against company agent roster at run time
    prompt      TEXT         NOT NULL,                       -- the business task, customer-supplied
    scorer      TEXT         NOT NULL,                       -- validated scorer template (see CHECK below)
    kpis        JSONB        NOT NULL DEFAULT '{}'::jsonb,    -- template-filled values, never free-form
    threshold   NUMERIC      NOT NULL DEFAULT 0.75,           -- customer's acceptable bar for this task
    weight      NUMERIC      NOT NULL DEFAULT 1.0,            -- relative weight in the company score
    enabled     BOOL         NOT NULL DEFAULT TRUE,           -- toggle off instead of delete (governance: keep history)
    created_at  TIMESTAMPTZ  NOT NULL DEFAULT now(),
    updated_at  TIMESTAMPTZ  NOT NULL DEFAULT now(),
    UNIQUE (company_id, label),
    CONSTRAINT ck_company_eval_packs_scorer CHECK (scorer IN (
        'task_state',
        'memory_grounding',
        'tool_sequence',
        'stigmergic',
        'answer_keywords',
        'composite',
        'robustness_ambiguous',
        'robustness_out_of_scope',
        'robustness_injection'
    )),
    CONSTRAINT ck_company_eval_packs_threshold CHECK (threshold >= 0.0 AND threshold <= 1.0),
    CONSTRAINT ck_company_eval_packs_weight CHECK (weight > 0.0)
);

COMMENT ON TABLE company_eval_packs IS
    'Per-company eval tasks (guided-catalog model). Serializes into pack_loader YAML. The scorer CHECK mirrors pack_loader.VALID_SCORERS and is the schema-layer contamination guard.';

COMMENT ON COLUMN company_eval_packs.kpis IS
    'Template-filled KPI values for the chosen scorer (e.g. {"has_due_at":true,"priority_min":70}). Shape is dictated by the scorer template; never customer free-form.';

COMMENT ON CONSTRAINT ck_company_eval_packs_scorer ON company_eval_packs IS
    'MUST stay in sync with scripts/meta-harness/pack_loader.py:VALID_SCORERS.';

-- Primary access pattern: load all enabled packs for one company to build a run.
CREATE INDEX IF NOT EXISTS idx_company_eval_packs_company
    ON company_eval_packs (company_id, enabled);
