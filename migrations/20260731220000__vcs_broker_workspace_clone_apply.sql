-- Applying a recorded clone divergence back onto its parent snapshot (y5x).
--
-- 20260731210000 gave a diverged clone a governed way to SAY so. This gives it
-- a governed way to have been RESOLVED: `reconciled` is the outcome where the
-- parent snapshot was fast-forwarded to the clone's content, as distinct from
-- `torn_down`, where the clone was discarded and the parent never moved. Those
-- are different facts about the repository and collapsing them into one state
-- would make the ledger unable to answer "did this work land?".
--
-- `reconciled` is deliberately NOT terminal: a reconciled clone is still a
-- published artifact that must eventually be retired, so reconciled ->
-- torn_down stays legal.

ALTER TABLE company_vcs_broker_workspace_clones
    DROP CONSTRAINT company_vcs_broker_workspace_clones_state_chk;
ALTER TABLE company_vcs_broker_workspace_clones
    ADD CONSTRAINT company_vcs_broker_workspace_clones_state_chk
    CHECK (state IN ('created', 'reconciliation_required', 'reconciled', 'torn_down'));

ALTER TABLE company_vcs_broker_workspace_clone_events
    DROP CONSTRAINT company_vcs_broker_workspace_clone_events_kind_chk;
ALTER TABLE company_vcs_broker_workspace_clone_events
    ADD CONSTRAINT company_vcs_broker_workspace_clone_events_kind_chk
    CHECK (kind IN ('created', 'reconciliation_required', 'reconciled', 'torn_down'));

-- Transitions, restated in full rather than patched, so the legal graph is
-- readable in one place:
--   created                 -> reconciliation_required | torn_down
--   reconciliation_required -> reconciled | torn_down
--   reconciled              -> torn_down
-- A clone can never return to `created`, and `reconciled` can only be reached
-- from a recorded divergence — applying requires a proof to apply.
CREATE OR REPLACE FUNCTION company_vcs_broker_workspace_clone_enforce_update()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    IF ROW(
        NEW.company_id, NEW.clone_workspace_slug, NEW.parent_workspace_slug,
        NEW.repository_id, NEW.repository_generation, NEW.task_id, NEW.run_id,
        NEW.agent_id, NEW.generation, NEW.backend, NEW.clone_backend,
        NEW.content_digest, NEW.parent_device, NEW.parent_inode,
        NEW.clone_device, NEW.clone_inode, NEW.created_at
    ) IS DISTINCT FROM ROW(
        OLD.company_id, OLD.clone_workspace_slug, OLD.parent_workspace_slug,
        OLD.repository_id, OLD.repository_generation, OLD.task_id, OLD.run_id,
        OLD.agent_id, OLD.generation, OLD.backend, OLD.clone_backend,
        OLD.content_digest, OLD.parent_device, OLD.parent_inode,
        OLD.clone_device, OLD.clone_inode, OLD.created_at
    ) THEN
        RAISE EXCEPTION 'Company OS VCS broker workspace clone identity is immutable';
    END IF;
    IF NEW.state <> OLD.state AND NOT (
        (OLD.state = 'created'
            AND NEW.state IN ('reconciliation_required', 'torn_down'))
        OR (OLD.state = 'reconciliation_required'
            AND NEW.state IN ('reconciled', 'torn_down'))
        OR (OLD.state = 'reconciled' AND NEW.state = 'torn_down')
    ) THEN
        RAISE EXCEPTION 'illegal Company OS VCS broker workspace clone transition: % -> %',
            OLD.state, NEW.state;
    END IF;
    RETURN NEW;
END;
$$;

-- Authorization for an apply, called BEFORE the broker touches the filesystem.
--
-- The apply is filesystem-first so the ledger can never claim content that did
-- not land. That ordering has a sharp edge: without a pre-check, an apply for a
-- divergence nobody ever recorded would swap the parent tree and only then be
-- refused, leaving the parent changed with no receipt. This is the gate that
-- makes the ordering safe — the broker asks whether this exact divergence is
-- applyable, and only then swaps.
--
-- Idempotent by construction: it admits `reconciled` as well as
-- `reconciliation_required`, because the crash-recovery retry re-authorizes an
-- apply that already landed.
CREATE OR REPLACE FUNCTION company_vcs_broker_assert_workspace_clone_divergence(
    p_capability_hash TEXT,
    p_company_id UUID,
    p_repository_id UUID, p_repository_generation BIGINT,
    p_task_id UUID, p_run_id UUID, p_agent_id TEXT,
    p_generation BIGINT, p_backend TEXT,
    p_clone_workspace_slug TEXT,
    p_previous_parent_digest TEXT, p_applied_digest TEXT
) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM public.company_vcs_workspace_assert_capability(
        p_capability_hash, p_company_id, p_repository_id,
        p_repository_generation, p_task_id, p_run_id, p_agent_id,
        p_generation, p_backend, p_clone_workspace_slug
    );
    IF p_previous_parent_digest !~ '^[0-9a-f]{64}$' OR p_applied_digest !~ '^[0-9a-f]{64}$' THEN
        RAISE EXCEPTION 'Company OS VCS broker clone reconciliation digest is malformed';
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM public.company_vcs_broker_workspace_clone_events e
         WHERE e.company_id = p_company_id
           AND e.clone_workspace_slug = p_clone_workspace_slug
           AND e.kind = 'reconciliation_required'
           AND e.evidence ->> 'parent_digest' = p_previous_parent_digest
           AND e.evidence ->> 'clone_digest' = p_applied_digest
    ) THEN
        RAISE EXCEPTION
            'Company OS VCS broker clone reconciliation has no matching recorded divergence';
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM public.company_vcs_broker_workspace_clones c
         WHERE c.company_id = p_company_id
           AND c.clone_workspace_slug = p_clone_workspace_slug
           AND c.state IN ('reconciliation_required', 'reconciled')
    ) THEN
        RAISE EXCEPTION
            'Company OS VCS broker workspace clone is not awaiting reconciliation';
    END IF;
END;
$$;

ALTER FUNCTION company_vcs_broker_assert_workspace_clone_divergence(
    TEXT,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,TEXT,TEXT
) OWNER TO hsm_vcs_ledger_owner;
REVOKE ALL ON FUNCTION company_vcs_broker_assert_workspace_clone_divergence(
    TEXT,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,TEXT,TEXT
) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION company_vcs_broker_assert_workspace_clone_divergence(
    TEXT,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,TEXT,TEXT
) TO hsm_vcs_broker;

-- Records that a recorded divergence was applied to the parent snapshot. The
-- filesystem swap has already happened when this runs: the broker performs the
-- atomic RENAME_SWAP first and records second, so the ledger can never claim a
-- reconciliation the filesystem did not perform. The reverse order would let a
-- crash between the two leave the ledger asserting content that is not there.
CREATE OR REPLACE FUNCTION company_vcs_broker_complete_workspace_clone_reconciliation(
    p_capability_hash TEXT,
    p_company_id UUID,
    p_repository_id UUID, p_repository_generation BIGINT,
    p_task_id UUID, p_run_id UUID, p_agent_id TEXT,
    p_generation BIGINT, p_backend TEXT,
    p_clone_workspace_slug TEXT,
    p_previous_parent_digest TEXT, p_applied_digest TEXT
) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_rows BIGINT;
BEGIN
    -- Same gate the broker already passed before it touched the filesystem, so
    -- capability, digest shape, and the existence of the recorded divergence are
    -- revalidated here rather than assumed from the earlier call. It asserts the
    -- capability itself, so there is no separate check above it.
    PERFORM public.company_vcs_broker_assert_workspace_clone_divergence(
        p_capability_hash, p_company_id, p_repository_id, p_repository_generation,
        p_task_id, p_run_id, p_agent_id, p_generation, p_backend,
        p_clone_workspace_slug, p_previous_parent_digest, p_applied_digest
    );

    UPDATE public.company_vcs_broker_workspace_clones
       SET state = 'reconciled', updated_at = now()
     WHERE company_id = p_company_id
       AND clone_workspace_slug = p_clone_workspace_slug
       AND state = 'reconciliation_required';
    GET DIAGNOSTICS v_rows = ROW_COUNT;
    IF v_rows = 0 THEN
        -- Already reconciled is an idempotent completion: the broker retries this
        -- after a crash between the swap and the ledger write.
        IF EXISTS (
            SELECT 1 FROM public.company_vcs_broker_workspace_clones c
             WHERE c.company_id = p_company_id
               AND c.clone_workspace_slug = p_clone_workspace_slug
               AND c.state = 'reconciled'
        ) THEN
            RETURN;
        END IF;
        RAISE EXCEPTION
            'Company OS VCS broker workspace clone is not awaiting reconciliation';
    END IF;

    INSERT INTO public.company_vcs_broker_workspace_clone_events
        (company_id, clone_workspace_slug, sequence, kind, evidence)
    SELECT p_company_id, p_clone_workspace_slug, COALESCE(MAX(sequence), 0) + 1,
           'reconciled',
           jsonb_build_object(
               'schema', 'hsm.company_os.vcs_broker_workspace_clone_event.v1',
               'previous_parent_digest', p_previous_parent_digest,
               'applied_digest', p_applied_digest
           )
      FROM public.company_vcs_broker_workspace_clone_events
     WHERE company_id = p_company_id AND clone_workspace_slug = p_clone_workspace_slug;
END;
$$;

ALTER FUNCTION company_vcs_broker_complete_workspace_clone_reconciliation(
    TEXT,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,TEXT,TEXT
) OWNER TO hsm_vcs_ledger_owner;
REVOKE ALL ON FUNCTION company_vcs_broker_complete_workspace_clone_reconciliation(
    TEXT,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,TEXT,TEXT
) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION company_vcs_broker_complete_workspace_clone_reconciliation(
    TEXT,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,TEXT,TEXT
) TO hsm_vcs_broker;
