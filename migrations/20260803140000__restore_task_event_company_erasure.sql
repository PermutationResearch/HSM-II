-- Preserve the immutable task-event ledger while allowing the supported
-- company-erasure cascade. This behavior was originally added by modifying
-- 20260730070000 after it had already been applied. Keep that historical file
-- byte-identical to its SQLx ledger checksum and carry the repair forward here.

CREATE OR REPLACE FUNCTION public.task_events_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    -- During a company cascade the tenant parent is already absent. Ordinary
    -- direct task-event deletion and every update remain forbidden.
    IF TG_OP = 'DELETE' AND NOT EXISTS (
        SELECT 1 FROM public.companies WHERE id = OLD.company_id
    ) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'task_events is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_trigger
         WHERE tgrelid='public.task_events'::regclass
           AND tgname='task_events_append_only_trg'
           AND NOT tgisinternal AND tgenabled='O' AND tgtype=27
    ) THEN
        RAISE EXCEPTION 'task event append-only trigger is missing or incompatible';
    END IF;
END
$$;
