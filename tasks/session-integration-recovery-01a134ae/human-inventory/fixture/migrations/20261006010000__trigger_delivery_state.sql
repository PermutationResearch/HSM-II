-- Per-subscription delivery state for trigger subscriptions: the attempt
-- watermark and the proactive-check state.
-- Design: docs/plans/2026-09-30-proactive-check-and-quiet-outcome.md
--
-- Why a side table instead of columns on company_trigger_subscriptions:
-- that table is a replay cache of whole-row snapshots
-- (company_trigger_subscription_events, 20260809181000). ADD COLUMN would
-- change to_jsonb(row) for every subscription without an event, and every
-- UPDATE of the row appends a snapshot. Per-tick delivery state must not
-- write to it.
--
-- Why no row-level security: the parent subscription table and the delivery
-- log have none, and the scheduler ticks read this table across companies
-- without a tenant context. Under FORCE RLS the watermark would be invisible
-- to the tick and the retry flood this table exists to stop would return.
-- Every query filters by subscription_id, which is company-scoped through
-- the parent row.

CREATE TABLE IF NOT EXISTS public.company_trigger_delivery_state (
    subscription_id       UUID PRIMARY KEY
        REFERENCES public.company_trigger_subscriptions(id) ON DELETE CASCADE,
    company_id            UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    -- Every delivery attempt (success, error, quiet, invalid check). The
    -- interval gate keys on this, so a failing subscription retries at its
    -- interval instead of on every tick.
    last_attempted_at     TIMESTAMPTZ NOT NULL,
    last_attempt_outcome  TEXT NOT NULL
        CHECK (last_attempt_outcome IN ('success', 'error', 'quiet', 'notified', 'invalid_check')),
    -- Proactive-check state; NULL for subscriptions without a check.
    check_last_outcome    TEXT CHECK (check_last_outcome IN ('quiet', 'notify', 'escalate')),
    check_quiet_reason    TEXT,
    check_reported_fingerprint TEXT,
    check_last_count      BIGINT,
    check_last_probe_error TEXT,
    check_quiet_streak    BIGINT NOT NULL DEFAULT 0 CHECK (check_quiet_streak >= 0),
    check_last_checked_at TIMESTAMPTZ,
    -- Last notify outcome; drives the notice rate limit.
    check_last_notified_at TIMESTAMPTZ,
    updated_at            TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS company_trigger_delivery_state_company_idx
    ON public.company_trigger_delivery_state(company_id);

REVOKE ALL ON public.company_trigger_delivery_state FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT, UPDATE ON public.company_trigger_delivery_state TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_trigger_delivery_state TO hsm_company_readonly;
    END IF;
END $$;

-- The delivery log gains two outcomes: 'quiet' (one row per entry into a quiet
-- streak, never one per tick) and 'notified'.
ALTER TABLE public.company_trigger_delivery_log
    DROP CONSTRAINT IF EXISTS company_trigger_delivery_log_outcome_check;
ALTER TABLE public.company_trigger_delivery_log
    ADD CONSTRAINT company_trigger_delivery_log_outcome_check
    CHECK (outcome IN ('success', 'error', 'skipped', 'quiet', 'notified'));
