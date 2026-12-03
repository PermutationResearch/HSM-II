-- Monotonic quality ratchet — the anti-"boiled frog" floor for every gate that
-- currently compares the system against its own recent self.
--
-- The problem this fixes. Every quality gate in the loop is a RELATIVE gate:
--
--   * `evaluate_swap_parity` admits a candidate within `tolerance` of the
--     INCUMBENT'S LATEST score, then writes the candidate in as the incumbent.
--     N adoptions each inside tolerance walk the bar down by up to N*tolerance,
--     and every single hop records `blocked: false`.
--   * `check_effectiveness_core` scores a patch as (pre - post)/pre where `pre`
--     is the trailing-7d failure count AT APPLY TIME. The worse the week, the
--     larger the denominator, and the easier it is to clear the rollback bar.
--   * `require_promotion_evidence` compares a candidate against a
--     `baseline_meta` supplied by whoever opened the improvement run.
--
-- Each gate is individually defensible and the composition drifts downward
-- without any step ever failing. That is the whole mechanism of the boiled
-- frog: no single decision is wrong, and the standard is a function of recent
-- (already degraded) performance.
--
-- The fix is one idea: record the best level ever DEMONSTRATED, and let
-- tolerance buy noise against that fixed high-water mark instead of funding a
-- random walk. `tolerance` stops being a per-step allowance and becomes a
-- fixed allowance against the best the system has ever actually shown.
--
-- Enforcement lives in the database, not in the handlers, for the same reason
-- the ledger-checkpoint monotonicity trigger does (20260806120000): the actor
-- this guards against is the system itself, so a rule that only holds when
-- callers behave guards nothing.
--
-- ── Instruments ────────────────────────────────────────────────────────────
--
-- A bound is only comparable to observations made with the same instrument, so
-- rows are pinned to `dataset_content_hash` and monotonicity is enforced WITHIN
-- one instrument lineage. That is deliberately not the same as forgetting:
-- editing the eval packs starts a fresh lineage, and
-- `company_quality_ratchet_carried()` still reports the best bound ever
-- established on ANY instrument, so "make the test easier" surfaces as a
-- carried-but-unverified claim instead of a silently clean slate. Callers are
-- expected to treat that state as fail-closed (no comparable evidence), never
-- as "no floor".
--
-- ── What this does NOT claim ───────────────────────────────────────────────
--
-- The trigger cannot tell a human from a script; it can only tell that the
-- writer named a non-automated actor and gave a reason. The real binding of
-- `established_by` to a verified principal happens at the admission layer in
-- the release handler. What the trigger guarantees on its own is narrower and
-- still worth having: no automated writer can lower a bound, and no lowering of
-- any kind can happen silently or without an attributed reason.

CREATE TABLE IF NOT EXISTS company_quality_ratchet (
    id                  UUID        PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID        NOT NULL REFERENCES companies(id) ON DELETE CASCADE,

    -- What is bounded. `metric_key` sub-scopes metrics that are per-subject
    -- (a failure class, an improvement-run primary metric name); '' for the
    -- company-wide eval metrics, so uniqueness and lookups never deal in NULLs.
    metric              TEXT        NOT NULL,
    metric_key          TEXT        NOT NULL DEFAULT '',

    -- Direction of goodness. Scores ratchet up; failure counts and error rates
    -- ratchet down. Stored per lineage and pinned by the trigger so a metric
    -- cannot silently flip direction and turn the floor into a ceiling.
    higher_is_better    BOOLEAN     NOT NULL,

    -- The high-water mark itself: the best level ever demonstrated on this
    -- instrument. Gates apply their own tolerance against it.
    bound_value         NUMERIC     NOT NULL,

    -- 'establish' — first bound for this lineage.
    -- 'raise'     — an observation beat the standing bound (automatic).
    -- 'release'   — a human deliberately lowered it. Requires a reason.
    direction           TEXT        NOT NULL,

    -- Who caused this row. Automated writers may only establish/raise.
    established_by      TEXT        NOT NULL,
    release_reason      TEXT,

    -- The instrument this bound was demonstrated on, and the evidence.
    dataset_content_hash TEXT       NOT NULL,
    source_run_id       UUID,
    evidence            JSONB       NOT NULL DEFAULT '{}'::jsonb,

    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),

    CONSTRAINT company_quality_ratchet_metric_check
        CHECK (metric IN ('mean_score', 'finalize_rate', 'error_rate',
                          'failure_class_7d', 'improvement_run')),
    CONSTRAINT company_quality_ratchet_direction_check
        CHECK (direction IN ('establish', 'raise', 'release')),
    CONSTRAINT company_quality_ratchet_established_by_check
        CHECK (length(btrim(established_by)) > 0),
    -- 64 hex: either the eval-pack content hash, or the all-zero sentinel for
    -- metrics no eval pack measures (see company_quality_bound).
    CONSTRAINT company_quality_ratchet_dataset_check
        CHECK (dataset_content_hash ~ '^[0-9a-f]{64}$'),
    -- A release without a stated reason is exactly the silent slip this table
    -- exists to prevent.
    CONSTRAINT company_quality_ratchet_release_reason_check
        CHECK (
            direction <> 'release'
            OR length(btrim(COALESCE(release_reason, ''))) > 0
        )
);

COMMENT ON TABLE company_quality_ratchet IS
    'Append-only high-water marks per (company, metric, metric_key, instrument). Bounds move toward better automatically and away from better only via an attributed human release. Gates read the bound and apply their own tolerance against it, so tolerance is an allowance against the best level ever demonstrated rather than a per-step allowance against the previous step.';

COMMENT ON COLUMN company_quality_ratchet.dataset_content_hash IS
    'Instrument the bound was demonstrated on. Monotonicity is enforced within one hash; company_quality_ratchet_carried() reports across hashes so an eval-pack edit surfaces as a carried-but-unverified claim rather than a clean slate.';

-- Newest row per lineage is the standing bound; every lookup is this shape.
CREATE INDEX IF NOT EXISTS company_quality_ratchet_lineage_idx
    ON company_quality_ratchet
       (company_id, metric, metric_key, dataset_content_hash, created_at DESC);

-- Cross-instrument carried claim.
CREATE INDEX IF NOT EXISTS company_quality_ratchet_carried_idx
    ON company_quality_ratchet (company_id, metric, metric_key, created_at DESC);

-- ── Monotonicity, direction pinning, and human-only release ─────────────────

CREATE OR REPLACE FUNCTION public.company_quality_ratchet_forward_only()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    prior       RECORD;
    actor       TEXT := lower(btrim(NEW.established_by));
    is_automated BOOLEAN;
BEGIN
    -- Writers that are part of the loop being measured. They may demonstrate a
    -- better level; they may never decide the standard should be lower.
    is_automated := actor IN (
        'system', 'automation', 'scheduler', 'eval_scheduler',
        'model_governance', 'quality_ratchet', 'self_improvement',
        'self_improvement_daemon'
    ) OR actor LIKE '%\_daemon' OR actor LIKE 'agent:%';

    SELECT bound_value, higher_is_better
      INTO prior
      FROM public.company_quality_ratchet
     WHERE company_id = NEW.company_id
       AND metric = NEW.metric
       AND metric_key = NEW.metric_key
       AND dataset_content_hash = NEW.dataset_content_hash
     ORDER BY created_at DESC, id DESC
     LIMIT 1;

    IF NOT FOUND THEN
        -- First bound on this instrument. Nothing to regress against, so a
        -- release is meaningless here and almost certainly a mistake.
        IF NEW.direction <> 'establish' THEN
            RAISE EXCEPTION
                'first quality bound for %/% on this instrument must be direction=establish, got %',
                NEW.metric, NEW.metric_key, NEW.direction
                USING ERRCODE = 'check_violation';
        END IF;
        RETURN NEW;
    END IF;

    IF NEW.direction = 'establish' THEN
        RAISE EXCEPTION
            'quality bound for %/% is already established on this instrument; use raise or release',
            NEW.metric, NEW.metric_key
            USING ERRCODE = 'check_violation';
    END IF;

    -- A metric that flips direction turns its own floor into a ceiling and
    -- every comparison built on it silently inverts.
    IF NEW.higher_is_better IS DISTINCT FROM prior.higher_is_better THEN
        RAISE EXCEPTION
            'quality bound for %/% cannot change direction (higher_is_better % -> %)',
            NEW.metric, NEW.metric_key, prior.higher_is_better, NEW.higher_is_better
            USING ERRCODE = 'check_violation';
    END IF;

    IF NEW.direction = 'raise' THEN
        -- "Raise" means toward better, which for a downward metric is a
        -- smaller number. A raise that does not actually improve on the
        -- standing bound is a no-op the caller should not have written, and
        -- letting it through would allow a drift-by-equal-steps loophole.
        IF NEW.higher_is_better AND NEW.bound_value <= prior.bound_value THEN
            RAISE EXCEPTION
                'quality bound for %/% would not raise: % is not better than standing bound %',
                NEW.metric, NEW.metric_key, NEW.bound_value, prior.bound_value
                USING ERRCODE = 'check_violation';
        END IF;
        IF NOT NEW.higher_is_better AND NEW.bound_value >= prior.bound_value THEN
            RAISE EXCEPTION
                'quality bound for %/% would not raise: % is not better than standing bound %',
                NEW.metric, NEW.metric_key, NEW.bound_value, prior.bound_value
                USING ERRCODE = 'check_violation';
        END IF;
        RETURN NEW;
    END IF;

    -- direction = 'release': the only way a bound moves away from better.
    IF is_automated THEN
        RAISE EXCEPTION
            'automated actor % may not release the quality bound for %/%; a release is a human decision',
            NEW.established_by, NEW.metric, NEW.metric_key
            USING ERRCODE = 'insufficient_privilege';
    END IF;

    -- A "release" that moves toward better is a mislabelled raise; keeping the
    -- labels honest is what makes the release history auditable.
    IF NEW.higher_is_better AND NEW.bound_value >= prior.bound_value THEN
        RAISE EXCEPTION
            'release for %/% does not lower the bound (% >= %); record it as a raise',
            NEW.metric, NEW.metric_key, NEW.bound_value, prior.bound_value
            USING ERRCODE = 'check_violation';
    END IF;
    IF NOT NEW.higher_is_better AND NEW.bound_value <= prior.bound_value THEN
        RAISE EXCEPTION
            'release for %/% does not lower the bound (% <= %); record it as a raise',
            NEW.metric, NEW.metric_key, NEW.bound_value, prior.bound_value
            USING ERRCODE = 'check_violation';
    END IF;

    RETURN NEW;
END
$$;

COMMENT ON FUNCTION public.company_quality_ratchet_forward_only() IS
    'Enforces the ratchet: bounds move toward better automatically, away from better only for a non-automated actor with a stated reason, and never change direction within a lineage.';

DROP TRIGGER IF EXISTS company_quality_ratchet_forward_only_trg
    ON public.company_quality_ratchet;
CREATE TRIGGER company_quality_ratchet_forward_only_trg
    BEFORE INSERT ON public.company_quality_ratchet
    FOR EACH ROW EXECUTE FUNCTION public.company_quality_ratchet_forward_only();

-- The bound history is evidence about how the standard moved. Rewriting it
-- would erase exactly the drift this table exists to make visible.
--
-- Company erasure is the one legitimate reason these rows disappear: the
-- company they describe is gone, and a right-to-erasure request must not be
-- blocked by an audit table about that company. PostgreSQL runs child cascade
-- triggers while the parent row is still visible, so trigger depth is the
-- reliable signal for an FK-driven delete — same idiom as
-- `company_os_region_events` (20260730090000). A direct DELETE by the runtime
-- is still refused.
CREATE OR REPLACE FUNCTION public.quality_ratchet_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' AND (
        pg_trigger_depth() > 1 OR NOT EXISTS (
            SELECT 1 FROM public.companies WHERE id = OLD.company_id
        )
    ) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION '% is append-only; % is forbidden', TG_TABLE_NAME, TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

COMMENT ON FUNCTION public.quality_ratchet_forbid_mutation() IS
    'Append-only guard for the quality-ratchet tables that still admits company-erasure cascades. Direct UPDATE or DELETE is refused with check_violation.';

REVOKE ALL ON FUNCTION public.quality_ratchet_forbid_mutation() FROM PUBLIC;

DROP TRIGGER IF EXISTS company_quality_ratchet_append_only_trg
    ON public.company_quality_ratchet;
CREATE TRIGGER company_quality_ratchet_append_only_trg
    BEFORE UPDATE OR DELETE ON public.company_quality_ratchet
    FOR EACH ROW EXECUTE FUNCTION public.quality_ratchet_forbid_mutation();

-- ── Lookups ────────────────────────────────────────────────────────────────

-- Standing bound for a metric on a given instrument. NULL means "no comparable
-- evidence" — which callers must treat as fail-closed, not as "no floor".
--
-- `p_instrument` is the caller's, not this function's, because only *some*
-- metrics are measured by the eval packs. A company's mean eval score is; the
-- weekly count of a failure class (which comes from `run_failure_events`) and
-- an improvement run's primary metric are not, and pinning those to the pack
-- hash would make an unrelated pack edit silently retire them. Callers pass
-- `company_eval_dataset_content_hash()` for eval-derived metrics and the
-- all-zero sentinel for metrics no eval pack measures.
CREATE OR REPLACE FUNCTION public.company_quality_bound(
    p_company    UUID,
    p_metric     TEXT,
    p_key        TEXT DEFAULT '',
    p_instrument TEXT DEFAULT NULL
)
RETURNS NUMERIC
LANGUAGE sql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
    SELECT r.bound_value
      FROM public.company_quality_ratchet r
     WHERE r.company_id = p_company
       AND r.metric = p_metric
       AND r.metric_key = COALESCE(p_key, '')
       AND r.dataset_content_hash = COALESCE(
             p_instrument,
             public.company_eval_dataset_content_hash(p_company))
     ORDER BY r.created_at DESC, r.id DESC
     LIMIT 1;
$$;

COMMENT ON FUNCTION public.company_quality_bound(UUID, TEXT, TEXT, TEXT) IS
    'Standing high-water bound for a metric on an instrument (defaulting to the company''s current eval-pack hash), or NULL when no bound has been demonstrated under it. NULL is absence of comparable evidence, not absence of a standard.';

-- Best bound ever demonstrated on ANY instrument, with the instrument it came
-- from. This is what makes an eval-pack edit visible: after one, the current
-- bound is NULL while the carried claim still reads 0.91 on the old hash.
CREATE OR REPLACE FUNCTION public.company_quality_ratchet_carried(
    p_company UUID,
    p_metric  TEXT,
    p_key     TEXT DEFAULT ''
)
RETURNS TABLE (bound_value NUMERIC, dataset_content_hash TEXT, established_at TIMESTAMPTZ)
LANGUAGE sql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
    WITH standing AS (
        SELECT DISTINCT ON (r.dataset_content_hash)
               r.bound_value, r.dataset_content_hash, r.created_at, r.higher_is_better
          FROM public.company_quality_ratchet r
         WHERE r.company_id = p_company
           AND r.metric = p_metric
           AND r.metric_key = COALESCE(p_key, '')
         ORDER BY r.dataset_content_hash, r.created_at DESC, r.id DESC
    )
    SELECT s.bound_value, s.dataset_content_hash, s.created_at
      FROM standing s
     ORDER BY
        CASE WHEN s.higher_is_better THEN s.bound_value END DESC NULLS LAST,
        CASE WHEN NOT s.higher_is_better THEN s.bound_value END ASC NULLS LAST
     LIMIT 1;
$$;

COMMENT ON FUNCTION public.company_quality_ratchet_carried(UUID, TEXT, TEXT) IS
    'Best bound ever demonstrated for a metric across all instruments, and which instrument demonstrated it. Compare against company_quality_bound() to detect a standard that an eval-pack edit left unverified.';

-- ── Instrument changes are events, not silence ─────────────────────────────
--
-- Editing the eval packs changes `company_eval_dataset_content_hash`, and the
-- dataset pin then correctly refuses to compare anything measured before the
-- edit against anything measured after. The side effect is that a previously
-- firing kill criterion flips to not-firing, every standing bound stops
-- applying, and the record of what this company could once do goes quiet — all
-- without a single row saying the standard moved. "Make the test easier" must
-- not be the cheapest way to clear a bad result.
--
-- This log is written by a trigger rather than by the pack handlers because the
-- handlers are not the only writer, and because the interesting case is
-- precisely the one where nobody meant to do it.

CREATE TABLE IF NOT EXISTS company_eval_instrument_log (
    id                   UUID        PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id           UUID        NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    dataset_content_hash TEXT        NOT NULL,
    previous_hash        TEXT,
    -- Bounds that were standing on `previous_hash` and are now unverified.
    -- Snapshotted here because the point is to be able to say "this edit
    -- retired a demonstrated 0.91" months later.
    invalidated_bounds   JSONB       NOT NULL DEFAULT '[]'::jsonb,
    changed_at           TIMESTAMPTZ NOT NULL DEFAULT now()
);

COMMENT ON TABLE company_eval_instrument_log IS
    'One row per change to a company''s eval-pack content hash, with the quality bounds that change left unverified. Makes "edit the packs" a visible act rather than a silent reset of every window and bound.';

CREATE INDEX IF NOT EXISTS company_eval_instrument_log_company_idx
    ON company_eval_instrument_log (company_id, changed_at DESC);

DROP TRIGGER IF EXISTS company_eval_instrument_log_append_only_trg
    ON public.company_eval_instrument_log;
CREATE TRIGGER company_eval_instrument_log_append_only_trg
    BEFORE UPDATE OR DELETE ON public.company_eval_instrument_log
    FOR EACH ROW EXECUTE FUNCTION public.quality_ratchet_forbid_mutation();

CREATE OR REPLACE FUNCTION public.company_eval_instrument_change_log()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_company   UUID := COALESCE(NEW.company_id, OLD.company_id);
    v_current   TEXT;
    v_previous  TEXT;
    v_bounds    JSONB;
BEGIN
    v_current := public.company_eval_dataset_content_hash(v_company);

    SELECT l.dataset_content_hash
      INTO v_previous
      FROM public.company_eval_instrument_log l
     WHERE l.company_id = v_company
     ORDER BY l.changed_at DESC, l.id DESC
     LIMIT 1;

    -- Unchanged, or a later row of the same statement already logged it.
    IF v_previous IS NOT DISTINCT FROM v_current THEN
        RETURN NULL;
    END IF;

    -- What this edit just took out of enforcement.
    SELECT COALESCE(jsonb_agg(b), '[]'::jsonb)
      INTO v_bounds
      FROM (
        SELECT DISTINCT ON (r.metric, r.metric_key)
               jsonb_build_object(
                   'metric', r.metric,
                   'metric_key', r.metric_key,
                   'bound_value', r.bound_value,
                   'established_at', r.created_at
               ) AS b
          FROM public.company_quality_ratchet r
         WHERE r.company_id = v_company
           AND r.dataset_content_hash = v_previous
         ORDER BY r.metric, r.metric_key, r.created_at DESC, r.id DESC
      ) s;

    INSERT INTO public.company_eval_instrument_log
        (company_id, dataset_content_hash, previous_hash, invalidated_bounds)
    VALUES (v_company, v_current, v_previous, v_bounds);

    INSERT INTO public.governance_events
        (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
    VALUES (
        v_company,
        'eval_instrument',
        'eval_instrument_changed',
        'eval_dataset',
        v_current,
        jsonb_build_object(
            'previous_hash', v_previous,
            'dataset_content_hash', v_current,
            'invalidated_bounds', v_bounds,
            'note', 'Eval-pack content changed. Kill-criteria windows reset and every quality bound established on the previous instrument is now unverified; re-run the evals before treating any gate result as evidence.'
        ),
        CASE WHEN jsonb_array_length(v_bounds) > 0 THEN 'warn' ELSE 'info' END,
        'system'
    );

    RETURN NULL;
END
$$;

COMMENT ON FUNCTION public.company_eval_instrument_change_log() IS
    'Records every change to a company''s eval-pack content hash, naming the quality bounds the change left unverified.';

DROP TRIGGER IF EXISTS company_eval_packs_instrument_change_trg
    ON public.company_eval_packs;
CREATE TRIGGER company_eval_packs_instrument_change_trg
    AFTER INSERT OR UPDATE OR DELETE ON public.company_eval_packs
    FOR EACH ROW EXECUTE FUNCTION public.company_eval_instrument_change_log();

-- Every company needs a baseline row, or its first pack edit reports a NULL
-- previous hash and reads as the beginning of history rather than as a change.
CREATE OR REPLACE FUNCTION public.company_eval_instrument_seed()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    INSERT INTO public.company_eval_instrument_log
        (company_id, dataset_content_hash, previous_hash)
    VALUES (NEW.id, public.company_eval_dataset_content_hash(NEW.id), NULL);
    RETURN NULL;
END
$$;

COMMENT ON FUNCTION public.company_eval_instrument_seed() IS
    'Records a new company''s starting eval instrument so its first pack edit is logged as a change with a real previous hash.';

DROP TRIGGER IF EXISTS companies_eval_instrument_seed_trg ON public.companies;
CREATE TRIGGER companies_eval_instrument_seed_trg
    AFTER INSERT ON public.companies
    FOR EACH ROW EXECUTE FUNCTION public.company_eval_instrument_seed();

-- Backfill the same baseline for companies that already exist.
INSERT INTO company_eval_instrument_log (company_id, dataset_content_hash, previous_hash)
SELECT c.id, public.company_eval_dataset_content_hash(c.id), NULL
  FROM companies c
 WHERE NOT EXISTS (
        SELECT 1 FROM company_eval_instrument_log l WHERE l.company_id = c.id
      );

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT ON public.company_quality_ratchet TO hsm_company_runtime;
        GRANT SELECT, INSERT ON public.company_eval_instrument_log TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_quality_ratchet TO hsm_company_readonly;
        GRANT SELECT ON public.company_eval_instrument_log TO hsm_company_readonly;
    END IF;
END
$$;
