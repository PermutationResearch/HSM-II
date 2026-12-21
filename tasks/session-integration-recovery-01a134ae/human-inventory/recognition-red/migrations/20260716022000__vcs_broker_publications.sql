-- Authoritative Company OS evidence for dedicated-UID broker publication.
-- Broker-private filesystem intents support local recovery but never authorize
-- a ledger transition; every mutation reasserts the exact scoped capability.

CREATE TABLE company_vcs_broker_publications (
    company_id              UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    request_id              UUID NOT NULL,
    repository_id           UUID NOT NULL,
    repository_generation   BIGINT NOT NULL,
    task_id                 UUID NOT NULL,
    run_id                  UUID NOT NULL,
    agent_id                TEXT NOT NULL,
    workspace_generation    BIGINT NOT NULL,
    workspace_slug          TEXT NOT NULL,
    backend                 TEXT NOT NULL,
    state                   TEXT NOT NULL DEFAULT 'prepared',
    content_digest          TEXT NOT NULL,
    vcs_commit_id           TEXT NOT NULL,
    vcs_change_id           TEXT,
    successor_device        BIGINT NOT NULL,
    successor_inode         BIGINT NOT NULL,
    predecessor_device      BIGINT,
    predecessor_inode       BIGINT,
    last_error_class        TEXT,
    created_at              TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at              TIMESTAMPTZ NOT NULL DEFAULT now(),
    completed_at            TIMESTAMPTZ,
    PRIMARY KEY (company_id, request_id),
    CONSTRAINT company_vcs_broker_publications_repository_fk
        FOREIGN KEY (company_id, repository_id, repository_generation)
        REFERENCES company_vcs_repositories
            (company_id, repository_id, generation) ON DELETE RESTRICT,
    CONSTRAINT company_vcs_broker_publications_run_task_fk
        FOREIGN KEY (company_id, task_id, run_id)
        REFERENCES agent_runs (company_id, task_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_vcs_broker_publications_backend_chk
        CHECK (backend IN ('git', 'jujutsu')),
    CONSTRAINT company_vcs_broker_publications_state_chk
        CHECK (state IN (
            'prepared', 'published', 'reconciliation_required',
            'commit_outcome_unverified', 'completed'
        )),
    CONSTRAINT company_vcs_broker_publications_identity_chk CHECK (
        repository_generation > 0
        AND workspace_generation >= 0
        AND btrim(agent_id) <> ''
        AND btrim(workspace_slug) <> ''
        AND content_digest ~ '^[0-9a-f]{64}$'
        AND vcs_commit_id ~ '^[0-9a-fA-F]{40}([0-9a-fA-F]{24})?$'
        AND successor_device >= 0
        AND successor_inode > 0
    ),
    CONSTRAINT company_vcs_broker_publications_change_chk CHECK (
        (backend = 'git' AND vcs_change_id IS NULL)
        OR (backend = 'jujutsu' AND vcs_change_id IS NOT NULL
            AND btrim(vcs_change_id) <> '' AND length(vcs_change_id) <= 128)
    ),
    CONSTRAINT company_vcs_broker_publications_predecessor_chk CHECK (
        (predecessor_device IS NULL AND predecessor_inode IS NULL)
        OR (predecessor_device >= 0 AND predecessor_inode > 0)
    ),
    CONSTRAINT company_vcs_broker_publications_error_chk CHECK (
        last_error_class IS NULL
        OR (btrim(last_error_class) <> '' AND length(last_error_class) <= 128)
    ),
    CONSTRAINT company_vcs_broker_publications_completion_chk CHECK (
        (state = 'completed' AND completed_at IS NOT NULL)
        OR (state <> 'completed' AND completed_at IS NULL)
    )
);

CREATE INDEX idx_company_vcs_broker_publications_reconcile
    ON company_vcs_broker_publications (company_id, state, updated_at)
    WHERE state IN ('prepared', 'published', 'reconciliation_required',
                    'commit_outcome_unverified');

CREATE TABLE company_vcs_broker_publication_events (
    company_id       UUID NOT NULL,
    request_id       UUID NOT NULL,
    sequence         BIGINT NOT NULL,
    kind             TEXT NOT NULL,
    error_class      TEXT,
    evidence         JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, request_id, sequence),
    CONSTRAINT company_vcs_broker_publication_events_parent_fk
        FOREIGN KEY (company_id, request_id)
        REFERENCES company_vcs_broker_publications (company_id, request_id)
        ON DELETE CASCADE,
    CONSTRAINT company_vcs_broker_publication_events_kind_chk CHECK (
        kind IN ('prepared', 'published', 'reconciliation_required',
                 'commit_outcome_unverified', 'completed')
    ),
    CONSTRAINT company_vcs_broker_publication_events_evidence_chk
        CHECK (jsonb_typeof(evidence) = 'object')
);

CREATE OR REPLACE FUNCTION company_vcs_broker_publication_enforce_update()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    IF ROW(
        NEW.company_id, NEW.request_id, NEW.repository_id,
        NEW.repository_generation, NEW.task_id, NEW.run_id, NEW.agent_id,
        NEW.workspace_generation, NEW.workspace_slug, NEW.backend,
        NEW.content_digest, NEW.vcs_commit_id, NEW.vcs_change_id,
        NEW.successor_device, NEW.successor_inode,
        NEW.predecessor_device, NEW.predecessor_inode, NEW.created_at
    ) IS DISTINCT FROM ROW(
        OLD.company_id, OLD.request_id, OLD.repository_id,
        OLD.repository_generation, OLD.task_id, OLD.run_id, OLD.agent_id,
        OLD.workspace_generation, OLD.workspace_slug, OLD.backend,
        OLD.content_digest, OLD.vcs_commit_id, OLD.vcs_change_id,
        OLD.successor_device, OLD.successor_inode,
        OLD.predecessor_device, OLD.predecessor_inode, OLD.created_at
    ) THEN
        RAISE EXCEPTION 'Company OS VCS broker publication identity is immutable';
    END IF;
    IF NEW.state <> OLD.state AND NOT (
        (OLD.state = 'prepared' AND NEW.state IN (
            'published', 'reconciliation_required', 'commit_outcome_unverified'
        ))
        OR (OLD.state = 'published' AND NEW.state IN (
            'completed', 'reconciliation_required', 'commit_outcome_unverified'
        ))
        OR (OLD.state = 'commit_outcome_unverified' AND NEW.state IN (
            'published', 'reconciliation_required', 'completed'
        ))
        OR (OLD.state = 'reconciliation_required'
            AND NEW.state IN ('published', 'completed'))
    ) THEN
        RAISE EXCEPTION 'illegal Company OS VCS broker publication transition: % -> %',
            OLD.state, NEW.state;
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER trg_company_vcs_broker_publications_enforce_update
    BEFORE UPDATE ON company_vcs_broker_publications
    FOR EACH ROW EXECUTE FUNCTION company_vcs_broker_publication_enforce_update();

CREATE TRIGGER trg_company_vcs_broker_publications_direct_dml
    BEFORE INSERT OR UPDATE OR DELETE ON company_vcs_broker_publications
    FOR EACH ROW EXECUTE FUNCTION company_vcs_workspace_direct_dml_guard();

CREATE TRIGGER trg_company_vcs_broker_publication_events_direct_dml
    BEFORE INSERT OR UPDATE OR DELETE ON company_vcs_broker_publication_events
    FOR EACH ROW EXECUTE FUNCTION company_vcs_workspace_direct_dml_guard();

CREATE TRIGGER trg_company_vcs_broker_publication_events_append_only
    BEFORE UPDATE OR DELETE ON company_vcs_broker_publication_events
    FOR EACH ROW EXECUTE FUNCTION company_vcs_workspace_intent_events_block_mutation();

CREATE OR REPLACE FUNCTION company_vcs_broker_prepare_publication(
    p_capability_hash TEXT,
    p_company_id UUID, p_request_id UUID,
    p_repository_id UUID, p_repository_generation BIGINT,
    p_task_id UUID, p_run_id UUID, p_agent_id TEXT,
    p_workspace_generation BIGINT, p_backend TEXT, p_workspace_slug TEXT,
    p_content_digest TEXT, p_vcs_commit_id TEXT, p_vcs_change_id TEXT,
    p_successor_device BIGINT, p_successor_inode BIGINT,
    p_predecessor_device BIGINT, p_predecessor_inode BIGINT
) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_rows BIGINT;
BEGIN
    PERFORM public.company_vcs_workspace_assert_capability(
        p_capability_hash, p_company_id, p_repository_id,
        p_repository_generation, p_task_id, p_run_id, p_agent_id,
        p_workspace_generation, p_backend, p_workspace_slug
    );
    INSERT INTO public.company_vcs_broker_publications (
        company_id, request_id, repository_id, repository_generation,
        task_id, run_id, agent_id, workspace_generation, workspace_slug,
        backend, content_digest, vcs_commit_id, vcs_change_id,
        successor_device, successor_inode, predecessor_device, predecessor_inode
    ) VALUES (
        p_company_id, p_request_id, p_repository_id, p_repository_generation,
        p_task_id, p_run_id, p_agent_id, p_workspace_generation, p_workspace_slug,
        p_backend, p_content_digest, p_vcs_commit_id, p_vcs_change_id,
        p_successor_device, p_successor_inode, p_predecessor_device, p_predecessor_inode
    ) ON CONFLICT (company_id, request_id) DO NOTHING;
    GET DIAGNOSTICS v_rows = ROW_COUNT;
    IF v_rows = 0 AND NOT EXISTS (
        SELECT 1 FROM public.company_vcs_broker_publications p
         WHERE p.company_id=p_company_id AND p.request_id=p_request_id
           AND p.repository_id=p_repository_id
           AND p.repository_generation=p_repository_generation
           AND p.task_id=p_task_id AND p.run_id=p_run_id
           AND p.agent_id=p_agent_id
           AND p.workspace_generation=p_workspace_generation
           AND p.workspace_slug=p_workspace_slug AND p.backend=p_backend
           AND p.content_digest=p_content_digest
           AND p.vcs_commit_id=p_vcs_commit_id
           AND p.vcs_change_id IS NOT DISTINCT FROM p_vcs_change_id
           AND p.successor_device=p_successor_device
           AND p.successor_inode=p_successor_inode
           AND p.predecessor_device IS NOT DISTINCT FROM p_predecessor_device
           AND p.predecessor_inode IS NOT DISTINCT FROM p_predecessor_inode
    ) THEN
        RAISE EXCEPTION 'conflicting Company OS VCS broker publication intent';
    END IF;
    IF v_rows = 1 THEN
        INSERT INTO public.company_vcs_broker_publication_events
            (company_id, request_id, sequence, kind, evidence)
        VALUES (
            p_company_id, p_request_id, 1, 'prepared',
            jsonb_build_object(
                'schema', 'hsm.company_os.vcs_broker_publication_event.v1',
                'content_digest', p_content_digest,
                'vcs_commit_id', p_vcs_commit_id,
                'vcs_change_id', p_vcs_change_id
            )
        );
    END IF;
END;
$$;

CREATE OR REPLACE FUNCTION company_vcs_broker_verify_prepared_publication(
    p_capability_hash TEXT,
    p_company_id UUID, p_request_id UUID,
    p_repository_id UUID, p_repository_generation BIGINT,
    p_task_id UUID, p_run_id UUID, p_agent_id TEXT,
    p_workspace_generation BIGINT, p_backend TEXT, p_workspace_slug TEXT,
    p_content_digest TEXT, p_vcs_commit_id TEXT, p_vcs_change_id TEXT,
    p_successor_device BIGINT, p_successor_inode BIGINT,
    p_predecessor_device BIGINT, p_predecessor_inode BIGINT
) RETURNS BOOLEAN
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM public.company_vcs_workspace_assert_capability(
        p_capability_hash, p_company_id, p_repository_id,
        p_repository_generation, p_task_id, p_run_id, p_agent_id,
        p_workspace_generation, p_backend, p_workspace_slug
    );
    RETURN EXISTS (
        SELECT 1 FROM public.company_vcs_broker_publications p
         WHERE p.company_id=p_company_id AND p.request_id=p_request_id
           AND p.repository_id=p_repository_id
           AND p.repository_generation=p_repository_generation
           AND p.task_id=p_task_id AND p.run_id=p_run_id
           AND p.agent_id=p_agent_id
           AND p.workspace_generation=p_workspace_generation
           AND p.workspace_slug=p_workspace_slug AND p.backend=p_backend
           AND p.state='prepared'
           AND p.content_digest=p_content_digest
           AND p.vcs_commit_id=p_vcs_commit_id
           AND p.vcs_change_id IS NOT DISTINCT FROM p_vcs_change_id
           AND p.successor_device=p_successor_device
           AND p.successor_inode=p_successor_inode
           AND p.predecessor_device IS NOT DISTINCT FROM p_predecessor_device
           AND p.predecessor_inode IS NOT DISTINCT FROM p_predecessor_inode
    );
END;
$$;

CREATE OR REPLACE FUNCTION company_vcs_broker_record_publication_published(
    p_capability_hash TEXT,
    p_company_id UUID, p_request_id UUID,
    p_repository_id UUID, p_repository_generation BIGINT,
    p_task_id UUID, p_run_id UUID, p_agent_id TEXT,
    p_workspace_generation BIGINT, p_backend TEXT, p_workspace_slug TEXT
) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_rows BIGINT;
BEGIN
    PERFORM public.company_vcs_workspace_assert_capability(
        p_capability_hash, p_company_id, p_repository_id,
        p_repository_generation, p_task_id, p_run_id, p_agent_id,
        p_workspace_generation, p_backend, p_workspace_slug
    );
    UPDATE public.company_vcs_broker_publications
       SET state='published', updated_at=now()
     WHERE company_id=p_company_id AND request_id=p_request_id
       AND repository_id=p_repository_id
       AND repository_generation=p_repository_generation
       AND task_id=p_task_id AND run_id=p_run_id AND agent_id=p_agent_id
       AND workspace_generation=p_workspace_generation
       AND backend=p_backend AND workspace_slug=p_workspace_slug
       AND state='prepared';
    GET DIAGNOSTICS v_rows = ROW_COUNT;
    IF v_rows <> 1 THEN RAISE NO_DATA_FOUND; END IF;
    INSERT INTO public.company_vcs_broker_publication_events
        (company_id, request_id, sequence, kind, evidence)
    SELECT p_company_id, p_request_id, COALESCE(MAX(sequence), 0) + 1,
           'published',
           jsonb_build_object(
               'schema', 'hsm.company_os.vcs_broker_publication_event.v1'
           )
      FROM public.company_vcs_broker_publication_events
     WHERE company_id=p_company_id AND request_id=p_request_id;
END;
$$;

CREATE OR REPLACE FUNCTION company_vcs_broker_verify_publication_state(
    p_capability_hash TEXT,
    p_company_id UUID, p_request_id UUID,
    p_repository_id UUID, p_repository_generation BIGINT,
    p_task_id UUID, p_run_id UUID, p_agent_id TEXT,
    p_workspace_generation BIGINT, p_backend TEXT, p_workspace_slug TEXT,
    p_expected_state TEXT
) RETURNS BOOLEAN
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_expected_state NOT IN ('published', 'completed') THEN
        RAISE EXCEPTION 'invalid broker publication verification state';
    END IF;
    PERFORM public.company_vcs_workspace_assert_capability(
        p_capability_hash, p_company_id, p_repository_id,
        p_repository_generation, p_task_id, p_run_id, p_agent_id,
        p_workspace_generation, p_backend, p_workspace_slug
    );
    RETURN EXISTS (
        SELECT 1 FROM public.company_vcs_broker_publications p
         WHERE p.company_id=p_company_id AND p.request_id=p_request_id
           AND p.repository_id=p_repository_id
           AND p.repository_generation=p_repository_generation
           AND p.task_id=p_task_id AND p.run_id=p_run_id
           AND p.agent_id=p_agent_id
           AND p.workspace_generation=p_workspace_generation
           AND p.backend=p_backend AND p.workspace_slug=p_workspace_slug
           AND p.state=p_expected_state
           AND 1 = (
               SELECT count(*)
                 FROM public.company_vcs_broker_publication_events e
                WHERE e.company_id=p_company_id AND e.request_id=p_request_id
                  AND e.kind=p_expected_state
           )
    );
END;
$$;

CREATE OR REPLACE FUNCTION company_vcs_broker_complete_publication(
    p_capability_hash TEXT,
    p_company_id UUID, p_request_id UUID,
    p_repository_id UUID, p_repository_generation BIGINT,
    p_task_id UUID, p_run_id UUID, p_agent_id TEXT,
    p_workspace_generation BIGINT, p_backend TEXT, p_workspace_slug TEXT
) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_rows BIGINT;
BEGIN
    PERFORM public.company_vcs_workspace_assert_capability(
        p_capability_hash, p_company_id, p_repository_id,
        p_repository_generation, p_task_id, p_run_id, p_agent_id,
        p_workspace_generation, p_backend, p_workspace_slug
    );
    UPDATE public.company_vcs_broker_publications
       SET state='completed', updated_at=now(), completed_at=now()
     WHERE company_id=p_company_id AND request_id=p_request_id
       AND repository_id=p_repository_id
       AND repository_generation=p_repository_generation
       AND task_id=p_task_id AND run_id=p_run_id AND agent_id=p_agent_id
       AND workspace_generation=p_workspace_generation
       AND backend=p_backend AND workspace_slug=p_workspace_slug
       AND state='published';
    GET DIAGNOSTICS v_rows = ROW_COUNT;
    IF v_rows <> 1 THEN RAISE NO_DATA_FOUND; END IF;
    INSERT INTO public.company_vcs_broker_publication_events
        (company_id, request_id, sequence, kind, evidence)
    SELECT p_company_id, p_request_id, COALESCE(MAX(sequence), 0) + 1,
           'completed',
           jsonb_build_object(
               'schema', 'hsm.company_os.vcs_broker_publication_event.v1'
           )
      FROM public.company_vcs_broker_publication_events
     WHERE company_id=p_company_id AND request_id=p_request_id;
END;
$$;

CREATE OR REPLACE FUNCTION company_vcs_broker_mark_publication_reconciliation(
    p_capability_hash TEXT,
    p_company_id UUID, p_request_id UUID,
    p_repository_id UUID, p_repository_generation BIGINT,
    p_task_id UUID, p_run_id UUID, p_agent_id TEXT,
    p_workspace_generation BIGINT, p_backend TEXT, p_workspace_slug TEXT,
    p_error_class TEXT
) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_rows BIGINT;
BEGIN
    PERFORM public.company_vcs_workspace_assert_capability(
        p_capability_hash, p_company_id, p_repository_id,
        p_repository_generation, p_task_id, p_run_id, p_agent_id,
        p_workspace_generation, p_backend, p_workspace_slug
    );
    UPDATE public.company_vcs_broker_publications
       SET state='reconciliation_required', last_error_class=p_error_class,
           updated_at=now(), completed_at=NULL
     WHERE company_id=p_company_id AND request_id=p_request_id
       AND repository_id=p_repository_id
       AND repository_generation=p_repository_generation
       AND task_id=p_task_id AND run_id=p_run_id AND agent_id=p_agent_id
       AND workspace_generation=p_workspace_generation
       AND backend=p_backend AND workspace_slug=p_workspace_slug
       AND state IN ('prepared', 'published', 'commit_outcome_unverified');
    GET DIAGNOSTICS v_rows = ROW_COUNT;
    IF v_rows <> 1 THEN RAISE NO_DATA_FOUND; END IF;
    INSERT INTO public.company_vcs_broker_publication_events
        (company_id, request_id, sequence, kind, error_class, evidence)
    SELECT p_company_id, p_request_id, COALESCE(MAX(sequence), 0) + 1,
           'reconciliation_required', p_error_class,
           jsonb_build_object(
               'schema', 'hsm.company_os.vcs_broker_publication_event.v1'
           )
      FROM public.company_vcs_broker_publication_events
     WHERE company_id=p_company_id AND request_id=p_request_id;
END;
$$;

CREATE OR REPLACE FUNCTION company_vcs_broker_mark_publication_commit_unverified(
    p_capability_hash TEXT,
    p_company_id UUID, p_request_id UUID,
    p_repository_id UUID, p_repository_generation BIGINT,
    p_task_id UUID, p_run_id UUID, p_agent_id TEXT,
    p_workspace_generation BIGINT, p_backend TEXT, p_workspace_slug TEXT,
    p_transition TEXT
) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_rows BIGINT;
    v_error_class TEXT;
BEGIN
    IF p_transition NOT IN ('published', 'completed') THEN
        RAISE EXCEPTION 'invalid broker publication ambiguous transition';
    END IF;
    PERFORM public.company_vcs_workspace_assert_capability(
        p_capability_hash, p_company_id, p_repository_id,
        p_repository_generation, p_task_id, p_run_id, p_agent_id,
        p_workspace_generation, p_backend, p_workspace_slug
    );
    v_error_class := p_transition || '_commit_outcome_unverified';
    UPDATE public.company_vcs_broker_publications
       SET state='commit_outcome_unverified', last_error_class=v_error_class,
           updated_at=now(), completed_at=NULL
     WHERE company_id=p_company_id AND request_id=p_request_id
       AND repository_id=p_repository_id
       AND repository_generation=p_repository_generation
       AND task_id=p_task_id AND run_id=p_run_id AND agent_id=p_agent_id
       AND workspace_generation=p_workspace_generation
       AND backend=p_backend AND workspace_slug=p_workspace_slug
       AND ((p_transition='published' AND state='prepared')
            OR (p_transition='completed' AND state='published'));
    GET DIAGNOSTICS v_rows = ROW_COUNT;
    IF v_rows <> 1 THEN RAISE NO_DATA_FOUND; END IF;
    INSERT INTO public.company_vcs_broker_publication_events
        (company_id, request_id, sequence, kind, error_class, evidence)
    SELECT p_company_id, p_request_id, COALESCE(MAX(sequence), 0) + 1,
           'commit_outcome_unverified', v_error_class,
           jsonb_build_object(
               'schema', 'hsm.company_os.vcs_broker_publication_event.v1',
               'transition', p_transition
           )
      FROM public.company_vcs_broker_publication_events
     WHERE company_id=p_company_id AND request_id=p_request_id;
END;
$$;

GRANT SELECT, INSERT, UPDATE, DELETE ON company_vcs_broker_publications,
    company_vcs_broker_publication_events TO hsm_vcs_ledger_owner;
ALTER FUNCTION company_vcs_broker_publication_enforce_update()
    OWNER TO hsm_vcs_ledger_owner;
ALTER FUNCTION company_vcs_broker_prepare_publication(
    TEXT,UUID,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,
    TEXT,TEXT,TEXT,BIGINT,BIGINT,BIGINT,BIGINT
) OWNER TO hsm_vcs_ledger_owner;
ALTER FUNCTION company_vcs_broker_verify_prepared_publication(
    TEXT,UUID,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,
    TEXT,TEXT,TEXT,BIGINT,BIGINT,BIGINT,BIGINT
) OWNER TO hsm_vcs_ledger_owner;
ALTER FUNCTION company_vcs_broker_record_publication_published(
    TEXT,UUID,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT
) OWNER TO hsm_vcs_ledger_owner;
ALTER FUNCTION company_vcs_broker_verify_publication_state(
    TEXT,UUID,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,TEXT
) OWNER TO hsm_vcs_ledger_owner;
ALTER FUNCTION company_vcs_broker_complete_publication(
    TEXT,UUID,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT
) OWNER TO hsm_vcs_ledger_owner;
ALTER FUNCTION company_vcs_broker_mark_publication_reconciliation(
    TEXT,UUID,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,TEXT
) OWNER TO hsm_vcs_ledger_owner;
ALTER FUNCTION company_vcs_broker_mark_publication_commit_unverified(
    TEXT,UUID,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,TEXT
) OWNER TO hsm_vcs_ledger_owner;
REVOKE ALL ON FUNCTION company_vcs_broker_prepare_publication(
    TEXT,UUID,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,
    TEXT,TEXT,TEXT,BIGINT,BIGINT,BIGINT,BIGINT
) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_vcs_broker_verify_prepared_publication(
    TEXT,UUID,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,
    TEXT,TEXT,TEXT,BIGINT,BIGINT,BIGINT,BIGINT
) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_vcs_broker_record_publication_published(
    TEXT,UUID,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT
) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_vcs_broker_verify_publication_state(
    TEXT,UUID,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,TEXT
) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_vcs_broker_complete_publication(
    TEXT,UUID,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT
) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_vcs_broker_mark_publication_reconciliation(
    TEXT,UUID,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,TEXT
) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_vcs_broker_mark_publication_commit_unverified(
    TEXT,UUID,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,TEXT
) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION company_vcs_broker_prepare_publication(
    TEXT,UUID,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,
    TEXT,TEXT,TEXT,BIGINT,BIGINT,BIGINT,BIGINT
) TO hsm_vcs_broker;
GRANT EXECUTE ON FUNCTION company_vcs_broker_verify_prepared_publication(
    TEXT,UUID,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,
    TEXT,TEXT,TEXT,BIGINT,BIGINT,BIGINT,BIGINT
) TO hsm_vcs_broker;
GRANT EXECUTE ON FUNCTION company_vcs_broker_record_publication_published(
    TEXT,UUID,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT
) TO hsm_vcs_broker;
GRANT EXECUTE ON FUNCTION company_vcs_broker_verify_publication_state(
    TEXT,UUID,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,TEXT
) TO hsm_vcs_broker;
GRANT EXECUTE ON FUNCTION company_vcs_broker_complete_publication(
    TEXT,UUID,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT
) TO hsm_vcs_broker;
GRANT EXECUTE ON FUNCTION company_vcs_broker_mark_publication_reconciliation(
    TEXT,UUID,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,TEXT
) TO hsm_vcs_broker;
GRANT EXECUTE ON FUNCTION company_vcs_broker_mark_publication_commit_unverified(
    TEXT,UUID,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,TEXT
) TO hsm_vcs_broker;
