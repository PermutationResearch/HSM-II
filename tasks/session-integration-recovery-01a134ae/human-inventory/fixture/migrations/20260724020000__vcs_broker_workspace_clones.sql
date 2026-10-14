-- Authoritative Company OS evidence for broker-governed copy-on-write workspace
-- clones (y5x). A clone materializes an isolated writable snapshot of a parent
-- published workspace; this ledger records its lineage, the copy-on-write
-- backend that served it, and its content identity. Like every VCS ledger
-- surface, every mutation reasserts the exact scoped capability -- and because a
-- clone has its OWN (distinct) workspace slug, the capability asserted is the
-- clone's, which the orchestrator that forks the subagent must issue first.

CREATE TABLE company_vcs_broker_workspace_clones (
    company_id              UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    clone_workspace_slug    TEXT NOT NULL,
    parent_workspace_slug   TEXT NOT NULL,
    repository_id           UUID NOT NULL,
    repository_generation   BIGINT NOT NULL,
    task_id                 UUID NOT NULL,
    run_id                  UUID NOT NULL,
    agent_id                TEXT NOT NULL,
    generation              BIGINT NOT NULL,
    backend                 TEXT NOT NULL,
    clone_backend           TEXT NOT NULL,
    content_digest          TEXT NOT NULL,
    parent_device           BIGINT NOT NULL,
    parent_inode            BIGINT NOT NULL,
    clone_device            BIGINT NOT NULL,
    clone_inode             BIGINT NOT NULL,
    state                   TEXT NOT NULL DEFAULT 'created',
    created_at              TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at              TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, clone_workspace_slug),
    CONSTRAINT company_vcs_broker_workspace_clones_repository_fk
        FOREIGN KEY (company_id, repository_id, repository_generation)
        REFERENCES company_vcs_repositories
            (company_id, repository_id, generation) ON DELETE RESTRICT,
    CONSTRAINT company_vcs_broker_workspace_clones_run_task_fk
        FOREIGN KEY (company_id, task_id, run_id)
        REFERENCES agent_runs (company_id, task_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_vcs_broker_workspace_clones_backend_chk
        CHECK (backend IN ('git', 'jujutsu')),
    CONSTRAINT company_vcs_broker_workspace_clones_clone_backend_chk
        CHECK (clone_backend IN ('apple_clonefile', 'linux_reflink', 'recursive_copy')),
    CONSTRAINT company_vcs_broker_workspace_clones_state_chk
        CHECK (state IN ('created', 'reconciliation_required', 'torn_down')),
    CONSTRAINT company_vcs_broker_workspace_clones_identity_chk CHECK (
        repository_generation > 0
        AND generation >= 0
        AND btrim(agent_id) <> ''
        AND btrim(clone_workspace_slug) <> ''
        AND btrim(parent_workspace_slug) <> ''
        AND clone_workspace_slug <> parent_workspace_slug
        AND content_digest ~ '^[0-9a-f]{64}$'
        AND parent_device >= 0 AND parent_inode > 0
        AND clone_device >= 0 AND clone_inode > 0
        AND (clone_device, clone_inode) <> (parent_device, parent_inode)
    )
);

CREATE INDEX idx_company_vcs_broker_workspace_clones_parent
    ON company_vcs_broker_workspace_clones (company_id, parent_workspace_slug);

CREATE TABLE company_vcs_broker_workspace_clone_events (
    company_id            UUID NOT NULL,
    clone_workspace_slug  TEXT NOT NULL,
    sequence              BIGINT NOT NULL,
    kind                  TEXT NOT NULL,
    evidence              JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at            TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, clone_workspace_slug, sequence),
    CONSTRAINT company_vcs_broker_workspace_clone_events_parent_fk
        FOREIGN KEY (company_id, clone_workspace_slug)
        REFERENCES company_vcs_broker_workspace_clones
            (company_id, clone_workspace_slug) ON DELETE CASCADE,
    CONSTRAINT company_vcs_broker_workspace_clone_events_kind_chk CHECK (
        kind IN ('created', 'reconciliation_required', 'torn_down')
    ),
    CONSTRAINT company_vcs_broker_workspace_clone_events_evidence_chk
        CHECK (jsonb_typeof(evidence) = 'object')
);

CREATE TRIGGER trg_company_vcs_broker_workspace_clones_direct_dml
    BEFORE INSERT OR UPDATE OR DELETE ON company_vcs_broker_workspace_clones
    FOR EACH ROW EXECUTE FUNCTION company_vcs_workspace_direct_dml_guard();

CREATE TRIGGER trg_company_vcs_broker_workspace_clone_events_direct_dml
    BEFORE INSERT OR UPDATE OR DELETE ON company_vcs_broker_workspace_clone_events
    FOR EACH ROW EXECUTE FUNCTION company_vcs_workspace_direct_dml_guard();

CREATE TRIGGER trg_company_vcs_broker_workspace_clone_events_append_only
    BEFORE UPDATE OR DELETE ON company_vcs_broker_workspace_clone_events
    FOR EACH ROW EXECUTE FUNCTION company_vcs_workspace_intent_events_block_mutation();

-- Registers a materialized clone under the clone's own scoped capability. The
-- broker calls this as hsm_vcs_broker; SECURITY DEFINER runs it as the ledger
-- owner so the direct-DML guard admits the write. Idempotent on the clone slug.
CREATE OR REPLACE FUNCTION company_vcs_broker_register_workspace_clone(
    p_capability_hash TEXT,
    p_company_id UUID,
    p_repository_id UUID, p_repository_generation BIGINT,
    p_task_id UUID, p_run_id UUID, p_agent_id TEXT,
    p_generation BIGINT, p_backend TEXT,
    p_parent_workspace_slug TEXT, p_clone_workspace_slug TEXT,
    p_clone_backend TEXT, p_content_digest TEXT,
    p_parent_device BIGINT, p_parent_inode BIGINT,
    p_clone_device BIGINT, p_clone_inode BIGINT
) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_rows BIGINT;
BEGIN
    -- The clone has its OWN (distinct) workspace slug, so the asserted
    -- capability is the clone's, not the parent's.
    PERFORM public.company_vcs_workspace_assert_capability(
        p_capability_hash, p_company_id, p_repository_id,
        p_repository_generation, p_task_id, p_run_id, p_agent_id,
        p_generation, p_backend, p_clone_workspace_slug
    );
    INSERT INTO public.company_vcs_broker_workspace_clones (
        company_id, clone_workspace_slug, parent_workspace_slug,
        repository_id, repository_generation, task_id, run_id, agent_id,
        generation, backend, clone_backend, content_digest,
        parent_device, parent_inode, clone_device, clone_inode
    ) VALUES (
        p_company_id, p_clone_workspace_slug, p_parent_workspace_slug,
        p_repository_id, p_repository_generation, p_task_id, p_run_id, p_agent_id,
        p_generation, p_backend, p_clone_backend, p_content_digest,
        p_parent_device, p_parent_inode, p_clone_device, p_clone_inode
    ) ON CONFLICT (company_id, clone_workspace_slug) DO NOTHING;
    GET DIAGNOSTICS v_rows = ROW_COUNT;
    IF v_rows = 0 AND NOT EXISTS (
        SELECT 1 FROM public.company_vcs_broker_workspace_clones c
         WHERE c.company_id=p_company_id
           AND c.clone_workspace_slug=p_clone_workspace_slug
           AND c.parent_workspace_slug=p_parent_workspace_slug
           AND c.repository_id=p_repository_id
           AND c.repository_generation=p_repository_generation
           AND c.task_id=p_task_id AND c.run_id=p_run_id
           AND c.agent_id=p_agent_id AND c.generation=p_generation
           AND c.backend=p_backend AND c.clone_backend=p_clone_backend
           AND c.content_digest=p_content_digest
           AND c.parent_device=p_parent_device AND c.parent_inode=p_parent_inode
           AND c.clone_device=p_clone_device AND c.clone_inode=p_clone_inode
    ) THEN
        RAISE EXCEPTION 'conflicting Company OS VCS broker workspace clone registration';
    END IF;
    IF v_rows = 1 THEN
        INSERT INTO public.company_vcs_broker_workspace_clone_events
            (company_id, clone_workspace_slug, sequence, kind, evidence)
        VALUES (
            p_company_id, p_clone_workspace_slug, 1, 'created',
            jsonb_build_object(
                'schema', 'hsm.company_os.vcs_broker_workspace_clone_event.v1',
                'parent_workspace_slug', p_parent_workspace_slug,
                'clone_backend', p_clone_backend,
                'content_digest', p_content_digest
            )
        );
    END IF;
END;
$$;

GRANT SELECT, INSERT, UPDATE, DELETE ON company_vcs_broker_workspace_clones,
    company_vcs_broker_workspace_clone_events TO hsm_vcs_ledger_owner;
ALTER FUNCTION company_vcs_broker_register_workspace_clone(
    TEXT,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,TEXT,TEXT,TEXT,
    BIGINT,BIGINT,BIGINT,BIGINT
) OWNER TO hsm_vcs_ledger_owner;
REVOKE ALL ON FUNCTION company_vcs_broker_register_workspace_clone(
    TEXT,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,TEXT,TEXT,TEXT,
    BIGINT,BIGINT,BIGINT,BIGINT
) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION company_vcs_broker_register_workspace_clone(
    TEXT,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,TEXT,TEXT,TEXT,
    BIGINT,BIGINT,BIGINT,BIGINT
) TO hsm_vcs_broker;
