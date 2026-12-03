-- Append-only enforcement for event ledgers the runtime could silently rewrite
-- (bead hsm-hhpx, epic hsm-collab-layer-trustworthy-core-eoqe).
--
-- Measured before writing this: nine %_events/%_receipts tables carried no
-- non-internal trigger, and seven of those also held runtime UPDATE/DELETE.
-- `governance_events_stored` — the canonical receipt ledger — was already
-- safe on both axes (INSERT,SELECT grant plus governance_events_append_only),
-- so this is an audit-integrity gap on the surrounding ledgers, not a hole in
-- the governance ledger.
--
-- The trigger, not the grant, is the enforcement. A trigger fires for every
-- role including the table owner; a grant only binds the role it names. The
-- grant narrowing below is defense in depth for `hsm_company_runtime`, which
-- is how `governance_events_stored` is already configured.
--
-- ERRCODE is `check_violation` (23514) to match the established idiom in
-- `20260730070000__immutable_task_event_ledger.sql`, which existing tests
-- (`replanner.rs`, `scenario_lab.rs`, `agent_channel.rs`) already assert on.

-- ── 1. Pure append-only ledgers ──────────────────────────────────────────────
--
-- Every table below was verified to have zero UPDATE/DELETE writers in Rust
-- before the trigger was added. `dead_star_royalty_events` is deliberately NOT
-- in this set — see section 2.

CREATE OR REPLACE FUNCTION public.event_ledger_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    RAISE EXCEPTION '% is append-only; % is forbidden', TG_TABLE_NAME, TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

COMMENT ON FUNCTION public.event_ledger_forbid_mutation() IS
    'Shared append-only guard for event ledgers with no legitimate rewriter. Raises check_violation on UPDATE or DELETE.';

DO $$
DECLARE
    ledger TEXT;
    -- hitl_override_events leads deliberately: a record of "a human approved
    -- this" that the runtime can silently rewrite is the weakest link in the
    -- set, because an operator auditing why an automated action was permitted
    -- could be reading a row the runtime edited afterwards.
    ledgers TEXT[] := ARRAY[
        'hitl_override_events',
        'run_execution_events',
        'company_os_agent_file_lease_events',
        'company_reputation_events',
        'company_scenario_events',
        'company_template_adoption_events'
    ];
BEGIN
    FOREACH ledger IN ARRAY ledgers LOOP
        IF to_regclass('public.' || ledger) IS NULL THEN
            CONTINUE;
        END IF;
        EXECUTE format(
            'DROP TRIGGER IF EXISTS %I ON public.%I',
            ledger || '_append_only_trg', ledger);
        EXECUTE format(
            'CREATE TRIGGER %I BEFORE UPDATE OR DELETE ON public.%I '
            'FOR EACH ROW EXECUTE FUNCTION public.event_ledger_forbid_mutation()',
            ledger || '_append_only_trg', ledger);
    END LOOP;
END
$$;

-- ── 2. dead_star_royalty_events — settlement is a legitimate rewrite ─────────
--
-- This table has an event-shaped name but carries mutable settlement state.
-- `dead_star.rs` settles a royalty by moving settlement_status 'pending' ->
-- 'settled' and stamping settled_at/settlement_meta. A blanket append-only
-- trigger would break that lane, so the guard is narrowed to exactly that
-- transition instead: everything identifying or financial stays immutable,
-- re-settlement is refused, and DELETE is refused outright.

CREATE OR REPLACE FUNCTION public.dead_star_royalty_settlement_only()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        RAISE EXCEPTION 'dead_star_royalty_events is not deletable'
            USING ERRCODE = 'check_violation';
    END IF;

    -- Identity, attribution and amount are immutable for the row's whole life.
    -- Payout attribution that can be edited after the fact is not evidence.
    IF NEW.id            IS DISTINCT FROM OLD.id
    OR NEW.company_id    IS DISTINCT FROM OLD.company_id
    OR NEW.contributor_id IS DISTINCT FROM OLD.contributor_id
    OR NEW.task_id       IS DISTINCT FROM OLD.task_id
    OR NEW.event_kind    IS DISTINCT FROM OLD.event_kind
    OR NEW.verdict       IS DISTINCT FROM OLD.verdict
    OR NEW.amount_usd    IS DISTINCT FROM OLD.amount_usd
    OR NEW.created_at    IS DISTINCT FROM OLD.created_at THEN
        RAISE EXCEPTION 'dead_star_royalty_events identity and amount are immutable'
            USING ERRCODE = 'check_violation';
    END IF;

    -- Settlement is one-way and one-shot: 'pending' is the only state a row
    -- may leave, and it may only leave for a terminal one.
    --
    -- Both terminal states are permitted, not just 'settled'. The column's own
    -- CHECK constraint admits 'cancelled', so the schema anticipates a
    -- cancellation lane even though `dead_star.rs` currently writes only the
    -- settlement. Refusing 'cancelled' here would narrow the domain model
    -- beyond what this hardening is for, and would surface as an opaque
    -- trigger error the day that lane is wired.
    IF OLD.settlement_status IS DISTINCT FROM 'pending' THEN
        RAISE EXCEPTION
            'dead_star_royalty_events is already %; re-settlement is forbidden',
            OLD.settlement_status
            USING ERRCODE = 'check_violation';
    END IF;

    IF NEW.settlement_status NOT IN ('settled', 'cancelled') THEN
        RAISE EXCEPTION
            'dead_star_royalty_events may only move pending -> settled|cancelled, not -> %',
            NEW.settlement_status
            USING ERRCODE = 'check_violation';
    END IF;

    RETURN NEW;
END
$$;

COMMENT ON FUNCTION public.dead_star_royalty_settlement_only() IS
    'Permits only the one-shot pending -> settled transition on dead_star_royalty_events. Identity/amount immutable, DELETE refused.';

DROP TRIGGER IF EXISTS dead_star_royalty_events_settlement_only_trg
    ON public.dead_star_royalty_events;
CREATE TRIGGER dead_star_royalty_events_settlement_only_trg
    BEFORE UPDATE OR DELETE ON public.dead_star_royalty_events
    FOR EACH ROW EXECUTE FUNCTION public.dead_star_royalty_settlement_only();

-- ── 3. Narrow the runtime grants ─────────────────────────────────────────────
--
-- Role DDL is conditional on the role existing: these migrations run against
-- shared catalogs under parallel sqlx tests, and unconditional role statements
-- race there. `hsm_company_migration_owner` keeps its grants — it owns the
-- schema and needs them for DDL; the triggers above bind it regardless.

DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        RETURN;
    END IF;

    -- Pure append-only ledgers: the runtime inserts and reads, nothing else.
    REVOKE UPDATE, DELETE ON
        public.hitl_override_events,
        public.run_execution_events,
        public.company_os_agent_file_lease_events,
        public.company_reputation_events,
        public.company_scenario_events,
        public.company_template_adoption_events
        FROM hsm_company_runtime;

    -- The royalty lane keeps UPDATE for the settlement transition the trigger
    -- above constrains, but has no reason to delete.
    REVOKE DELETE ON public.dead_star_royalty_events FROM hsm_company_runtime;
END
$$;
