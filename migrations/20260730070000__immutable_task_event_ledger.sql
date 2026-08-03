-- Task events are durable evidence, not mutable task state. Preserve the
-- rolling-deployment legacy writer while refusing stale/gapped direct inserts.

CREATE OR REPLACE FUNCTION public.sync_task_event_parent_sequence()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    parent_sequence BIGINT;
BEGIN
    SELECT next_event_seq
      INTO parent_sequence
      FROM public.tasks
     WHERE id = NEW.task_id
       AND company_id = NEW.company_id
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'task event parent does not match task/company identity'
            USING ERRCODE = 'foreign_key_violation';
    END IF;

    -- Current writers reserve the sequence by incrementing the parent in the
    -- same transaction, so equality is expected. A rolling old writer may be
    -- exactly one ahead and advances the parent here. Everything else is a
    -- stale replay or a gap and must fail closed.
    IF NEW.seq = parent_sequence THEN
        RETURN NEW;
    ELSIF NEW.seq = parent_sequence + 1 THEN
        UPDATE public.tasks
           SET next_event_seq = NEW.seq
         WHERE id = NEW.task_id
           AND company_id = NEW.company_id;
        RETURN NEW;
    END IF;

    RAISE EXCEPTION 'task event sequence must equal the reserved or next parent sequence'
        USING ERRCODE = 'check_violation';
END
$$;

CREATE OR REPLACE FUNCTION public.task_events_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    -- Preserve supported company erasure. During a company cascade the tenant
    -- parent is already absent; ordinary direct event deletion is forbidden.
    IF TG_OP = 'DELETE' AND NOT EXISTS (
        SELECT 1 FROM public.companies WHERE id = OLD.company_id
    ) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'task_events is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

DROP TRIGGER IF EXISTS task_events_append_only_trg ON public.task_events;
CREATE TRIGGER task_events_append_only_trg
    BEFORE UPDATE OR DELETE ON public.task_events
    FOR EACH ROW EXECUTE FUNCTION public.task_events_forbid_mutation();

CREATE OR REPLACE FUNCTION public.task_events_validate_recovery_identity()
RETURNS trigger
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF NEW.event_type LIKE 'recovery_proposal_%' AND NOT EXISTS (
        SELECT 1
          FROM public.tasks AS proposal
         WHERE proposal.id = NEW.task_id
           AND proposal.company_id = NEW.company_id
           AND proposal.parent_task_id IS NOT NULL
           AND proposal.parent_task_id::TEXT = NEW.payload->>'failed_task_id'
           AND NEW.payload->>'proposal_task_id' = NEW.task_id::TEXT
           AND proposal.capability_refs @> '[{"kind":"replanner","ref":"replan_proposal"}]'::JSONB
    ) THEN
        RAISE EXCEPTION 'recovery proposal event identity does not match its task parent'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

DROP TRIGGER IF EXISTS task_events_recovery_identity_trg ON public.task_events;
CREATE TRIGGER task_events_recovery_identity_trg
    BEFORE INSERT ON public.task_events
    FOR EACH ROW EXECUTE FUNCTION public.task_events_validate_recovery_identity();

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
    IF NOT EXISTS (
        SELECT 1 FROM pg_trigger
         WHERE tgrelid='public.task_events'::regclass
           AND tgname='task_events_recovery_identity_trg'
           AND NOT tgisinternal AND tgenabled='O' AND tgtype=7
    ) THEN
        RAISE EXCEPTION 'recovery event identity trigger is missing or incompatible';
    END IF;
END
$$;
