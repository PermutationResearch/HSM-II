-- Restore the selection-decision author validator's row lock (bead hsm-7pr8
-- fallout, found via the tbh.1 full-suite verdict).
--
-- THE REGRESSION. Slice 2 (20260806110000) revoked the runtime role's UPDATE on
-- company_principal_tokens, which is correct and should stay. But this trigger
-- function is SECURITY INVOKER and takes a row lock:
--
--     SELECT token.* INTO token_row FROM company_principal_tokens ... FOR SHARE;
--
-- In PostgreSQL a locking clause requires UPDATE/DELETE privilege, not merely
-- SELECT. So after slice 2 the lock raised `permission denied for table
-- company_principal_tokens` and every governed selection-decision insert failed
-- with a 500. Measured directly as hsm_company_runtime: a plain SELECT on the
-- table returns rows, `SELECT ... FOR SHARE` on the same table is refused.
--
-- Caught by company_os::flywheel_selector::claim_preparation_tests::
-- claim_safety_tests::runtime_role_can_prepare_and_replay_claim_without_raw_outbox_update,
-- which drives the production handler through a runtime-role pool. Slice 2's
-- verification ran work_package_api and work_package_governance only, so this
-- lane was never exercised.
--
-- THE FIX, and why not the alternatives. The lock is load-bearing: it pins the
-- token row so it cannot be revoked between validation and the decision being
-- written, and dropping it would open a TOCTOU window in an authorization
-- check. Re-granting UPDATE to the runtime would undo slice 2. So the function
-- becomes SECURITY DEFINER and runs as its owner, which retains UPDATE. It is
-- a pure validator -- it reads, locks and raises, and writes nothing -- so
-- running it with owner privileges grants no new authority. search_path was
-- already pinned and stays pinned.
--
-- This also future-proofs slice 4: the same function takes FOR SHARE on
-- company_agents, so narrowing that table's runtime UPDATE grant would have
-- reintroduced exactly this failure.
--
-- Body below is the live definition with SECURITY DEFINER added; nothing else
-- is changed. Original: 20260729235930__flywheel_selection_author_identity.sql

CREATE OR REPLACE FUNCTION public.company_flywheel_selection_decisions_validate_author_identity()
 RETURNS trigger
 LANGUAGE plpgsql
 SET search_path TO 'pg_catalog', 'public'
 SECURITY DEFINER
AS $function$
DECLARE token_row public.company_principal_tokens%ROWTYPE;
BEGIN
    IF NEW.author_principal_kind IS NULL
       OR NEW.author_principal_id IS NULL
       OR NEW.author_principal_token_id IS NULL
    THEN
        RAISE EXCEPTION 'new selection decision requires authenticated immutable author identity'
            USING ERRCODE='23514';
    END IF;

    SELECT token.* INTO token_row
    FROM public.company_principal_tokens token
    WHERE token.company_id=NEW.company_id
      AND token.id=NEW.author_principal_token_id
      AND token.principal_kind=NEW.author_principal_kind
      AND token.principal_id=NEW.author_principal_id
    FOR SHARE;
    IF NOT FOUND
       OR token_row.status<>'active'
       OR (token_row.expires_at IS NOT NULL
           AND token_row.expires_at<=clock_timestamp())
    THEN
        RAISE EXCEPTION 'selection decision author token is not active and identity-bound'
            USING ERRCODE='23503';
    END IF;

    IF NEW.author_principal_kind='company_agent' THEN
        PERFORM 1 FROM public.company_agents agent
        WHERE agent.company_id=NEW.company_id
          AND agent.id=NEW.author_principal_id
          AND agent.status='active'
        FOR SHARE;
    ELSE
        PERFORM 1 FROM public.agent_bindings binding
        WHERE binding.company_id=NEW.company_id
          AND binding.id=NEW.author_principal_id
          AND binding.status='active'
        FOR SHARE;
    END IF;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'selection decision author principal is not active in this tenant'
            USING ERRCODE='23503';
    END IF;
    RETURN NEW;
END $function$;
