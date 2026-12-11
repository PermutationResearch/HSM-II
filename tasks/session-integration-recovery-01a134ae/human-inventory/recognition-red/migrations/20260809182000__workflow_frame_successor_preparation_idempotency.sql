-- Retry identity for frame-targeted successor preparation.
--
-- The fork ledger remains the source of truth.  This key only lets the
-- frame-to-fork preparation boundary recover the same committed fork after a
-- response-loss/crash; it is not a scheduler lease or a new execution mode.

ALTER TABLE public.company_os_run_forks
    ADD COLUMN successor_preparation_key TEXT
        CHECK (
            successor_preparation_key IS NULL
            OR successor_preparation_key ~ '^sha256:[0-9a-f]{64}$'
        );

CREATE UNIQUE INDEX company_os_run_forks_successor_preparation_key_uq
    ON public.company_os_run_forks(company_id, successor_preparation_key)
    WHERE successor_preparation_key IS NOT NULL;

-- The retry key is part of the fork's immutable identity.  Rewriting it would
-- let a committed preparation be rebound to a different request, so extend
-- the existing event-sourced projection guard before any caller can update it.
CREATE OR REPLACE FUNCTION public.company_run_fork_before_update()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('run_fork') THEN RETURN NEW; END IF;
    IF NEW.id IS DISTINCT FROM OLD.id OR NEW.company_id IS DISTINCT FROM OLD.company_id
       OR NEW.parent_run_id IS DISTINCT FROM OLD.parent_run_id
       OR NEW.fork_point_sequence IS DISTINCT FROM OLD.fork_point_sequence
       OR NEW.created_by IS DISTINCT FROM OLD.created_by
       OR NEW.created_at IS DISTINCT FROM OLD.created_at
       OR NEW.successor_preparation_key IS DISTINCT FROM OLD.successor_preparation_key THEN
        RAISE EXCEPTION 'run-fork identity is immutable; append a new fork instead'
            USING ERRCODE='check_violation';
    END IF;
    PERFORM public.company_run_fork_append_transition(
        OLD.company_id, OLD.id, to_jsonb(OLD), to_jsonb(NEW));
    RETURN NEW;
END
$$;

COMMENT ON COLUMN public.company_os_run_forks.successor_preparation_key IS
    'Deterministic frame/checkpoint/branch request identity used to replay one successor preparation; not execution authority.';
