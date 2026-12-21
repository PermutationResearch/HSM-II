-- Make the authority delegation projection's cascade escape explicit.
--
-- The authority event-sourcing migration already handles repair-owned nested
-- deletes separately.  Ordinary tenant erasure must be recognizable as a
-- PostgreSQL FK cascade too; relying only on the parent-row visibility check
-- left the catalog erasure gate unable to prove that this append-only trigger
-- cannot block company deletion.

CREATE OR REPLACE FUNCTION public.company_delegation_before_delete()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    previous_rebuild_kind TEXT;
BEGIN
    IF public.company_projection_rebuild_authorized('delegation') THEN
        -- A parent delete can cascade through child delegations.  Suppress
        -- the repair-owned parent tombstone, but temporarily leave repair
        -- mode for nested child triggers so every descendant receives its
        -- own canonical tombstone instead of silently disappearing.
        IF pg_trigger_depth() <= 1 THEN
            RETURN OLD;
        END IF;
        previous_rebuild_kind := current_setting('hsm.projection_rebuild_kind', TRUE);
        PERFORM set_config('hsm.projection_rebuild_kind', '', TRUE);
        PERFORM public.company_authority_append_transition(
            'delegation', OLD.company_id, OLD.id,
            public.company_authority_snapshot_from_row('delegation', to_jsonb(OLD)), NULL);
        PERFORM set_config('hsm.projection_rebuild_kind', previous_rebuild_kind, TRUE);
        RETURN OLD;
    END IF;

    -- Direct lifecycle deletes still append a canonical tombstone.  A delete
    -- arriving from the company FK cascade is the physical-retention boundary
    -- and must pass through without authoring a synthetic business event.
    IF pg_trigger_depth() > 1
       AND NOT EXISTS (
           SELECT 1 FROM public.companies WHERE id = OLD.company_id
       ) THEN
        RETURN OLD;
    END IF;
    PERFORM public.company_authority_append_transition(
        'delegation', OLD.company_id, OLD.id,
        public.company_authority_snapshot_from_row('delegation', to_jsonb(OLD)), NULL);
    RETURN OLD;
END
$$;

COMMENT ON FUNCTION public.company_delegation_before_delete() IS
    'Appends delegation tombstones for direct lifecycle deletes while explicitly allowing only nested company-erasure cascades to bypass history.';
