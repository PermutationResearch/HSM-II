-- A single admitted command may append more than one immutable snapshot for
-- the same run (for example, its baseline followed by an admission-owned
-- lifecycle transition). Command identity is unique in
-- company_event_command_envelopes and every participating lifecycle row is
-- bound through company_event_command_bindings. The older per-row unique
-- index incorrectly rejected the second event from the same transaction.

DO $$
BEGIN
    IF to_regclass('public.company_event_command_envelopes') IS NULL
       OR to_regclass('public.company_event_command_bindings') IS NULL THEN
        RAISE EXCEPTION
            'run lifecycle command idempotency requires the cross-ledger command envelope';
    END IF;
    IF NOT EXISTS (
        SELECT 1
          FROM pg_trigger
         WHERE tgrelid = 'public.company_run_lifecycle_events'::regclass
           AND tgname = 'company_event_command_after_insert'
           AND NOT tgisinternal
    ) THEN
        RAISE EXCEPTION
            'run lifecycle events are not bound to the cross-ledger command envelope';
    END IF;
END
$$;

DROP INDEX IF EXISTS public.company_run_lifecycle_events_idempotency_key_uq;

CREATE INDEX company_run_lifecycle_events_command_key_idx
    ON public.company_run_lifecycle_events(company_id, idempotency_key)
    WHERE idempotency_key IS NOT NULL;

COMMENT ON INDEX public.company_run_lifecycle_events_command_key_idx IS
    'Lookup index only. Command-level uniqueness is enforced once per company/key by company_event_command_envelopes, allowing one command to append multiple run lifecycle rows.';
