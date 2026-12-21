-- Governed VCS rewind points (bead hsm-console-rewind-snapshots-vcc).
--
-- Snapshot paths never cross this boundary. The ledger stores only an opaque,
-- broker-owned artifact key and binds it to the exact workspace generation and
-- content digest observed at a Signal -> Frame -> Execute -> Gate boundary.

CREATE TABLE IF NOT EXISTS company_vcs_rewind_points (
    snapshot_id UUID PRIMARY KEY,
    company_id UUID NOT NULL,
    workspace_slug TEXT NOT NULL,
    task_id UUID NOT NULL,
    run_id UUID NOT NULL,
    phase_boundary TEXT NOT NULL,
    repository_generation BIGINT NOT NULL,
    workspace_generation BIGINT NOT NULL,
    content_digest TEXT NOT NULL,
    artifact_key TEXT NOT NULL,
    backend TEXT NOT NULL,
    vcs_commit_id TEXT NOT NULL,
    vcs_change_id TEXT,
    status TEXT NOT NULL DEFAULT 'active',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    restored_at TIMESTAMPTZ,
    restored_by TEXT,
    UNIQUE (company_id, workspace_slug, phase_boundary, workspace_generation),
    UNIQUE (company_id, artifact_key),
    CONSTRAINT company_vcs_rewind_points_workspace_fk
        FOREIGN KEY (company_id, workspace_slug)
        REFERENCES company_vcs_workspace_intents (company_id, workspace_slug)
        ON DELETE RESTRICT,
    CONSTRAINT company_vcs_rewind_points_run_task_fk
        FOREIGN KEY (company_id, task_id, run_id)
        REFERENCES agent_runs (company_id, task_id, id)
        ON DELETE RESTRICT,
    CONSTRAINT company_vcs_rewind_points_phase_chk
        CHECK (phase_boundary IN ('signal', 'frame', 'execute', 'gate')),
    CONSTRAINT company_vcs_rewind_points_generation_chk
        CHECK (repository_generation > 0 AND workspace_generation > 0),
    CONSTRAINT company_vcs_rewind_points_digest_chk
        CHECK (content_digest ~ '^[0-9a-f]{64}$'),
    CONSTRAINT company_vcs_rewind_points_artifact_chk
        CHECK (artifact_key ~ '^rewind-[0-9a-f]{32}$'),
    CONSTRAINT company_vcs_rewind_points_backend_chk
        CHECK (backend IN ('git', 'jujutsu')),
    CONSTRAINT company_vcs_rewind_points_status_chk
        CHECK (status IN ('active', 'restored', 'invalidated')),
    CONSTRAINT company_vcs_rewind_points_restore_shape_chk CHECK (
        (status = 'restored' AND restored_at IS NOT NULL AND btrim(restored_by) <> '')
        OR (status <> 'restored' AND restored_at IS NULL AND restored_by IS NULL)
    )
);

CREATE INDEX IF NOT EXISTS idx_company_vcs_rewind_points_run
    ON company_vcs_rewind_points (company_id, run_id, created_at DESC);

CREATE OR REPLACE FUNCTION company_vcs_rewind_points_enforce_update()
RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    IF ROW(
        NEW.snapshot_id, NEW.company_id, NEW.workspace_slug, NEW.task_id, NEW.run_id,
        NEW.phase_boundary, NEW.repository_generation, NEW.workspace_generation,
        NEW.content_digest, NEW.artifact_key, NEW.backend, NEW.vcs_commit_id,
        NEW.vcs_change_id, NEW.created_at
    ) IS DISTINCT FROM ROW(
        OLD.snapshot_id, OLD.company_id, OLD.workspace_slug, OLD.task_id, OLD.run_id,
        OLD.phase_boundary, OLD.repository_generation, OLD.workspace_generation,
        OLD.content_digest, OLD.artifact_key, OLD.backend, OLD.vcs_commit_id,
        OLD.vcs_change_id, OLD.created_at
    ) THEN
        RAISE EXCEPTION 'Company OS VCS rewind point identity is immutable';
    END IF;
    IF NEW.status <> OLD.status AND NOT (
        OLD.status='active' AND NEW.status IN ('restored', 'invalidated')
    ) THEN
        RAISE EXCEPTION 'illegal Company OS VCS rewind transition: % -> %', OLD.status, NEW.status;
    END IF;
    IF OLD.status <> 'active' AND ROW(NEW.restored_at, NEW.restored_by)
        IS DISTINCT FROM ROW(OLD.restored_at, OLD.restored_by) THEN
        RAISE EXCEPTION 'completed Company OS VCS rewind proof is immutable';
    END IF;
    RETURN NEW;
END;
$$;

DROP TRIGGER IF EXISTS trg_company_vcs_rewind_points_enforce_update
    ON company_vcs_rewind_points;
CREATE TRIGGER trg_company_vcs_rewind_points_enforce_update
    BEFORE UPDATE ON company_vcs_rewind_points
    FOR EACH ROW EXECUTE FUNCTION company_vcs_rewind_points_enforce_update();

CREATE TABLE IF NOT EXISTS company_vcs_rewind_events (
    id BIGSERIAL PRIMARY KEY,
    company_id UUID NOT NULL,
    snapshot_id UUID NOT NULL REFERENCES company_vcs_rewind_points(snapshot_id) ON DELETE RESTRICT,
    event TEXT NOT NULL CHECK (event IN ('snapshot_recorded', 'restore_completed', 'restore_refused')),
    reason_code TEXT,
    evidence JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_vcs_rewind_events_evidence_chk
        CHECK (evidence->>'schema' = 'hsm.company_os.vcs_rewind_event.v1')
);

CREATE INDEX IF NOT EXISTS idx_company_vcs_rewind_events_snapshot
    ON company_vcs_rewind_events (company_id, snapshot_id, created_at);

CREATE OR REPLACE FUNCTION company_vcs_rewind_events_block_mutation()
RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'company_vcs_rewind_events is append-only; % is not permitted', TG_OP;
END;
$$;

DROP TRIGGER IF EXISTS trg_company_vcs_rewind_events_block_mutation
    ON company_vcs_rewind_events;
CREATE TRIGGER trg_company_vcs_rewind_events_block_mutation
    BEFORE UPDATE OR DELETE ON company_vcs_rewind_events
    FOR EACH ROW EXECUTE FUNCTION company_vcs_rewind_events_block_mutation();

GRANT SELECT, INSERT, UPDATE, DELETE ON company_vcs_rewind_points,
    company_vcs_rewind_events TO hsm_vcs_ledger_owner;
GRANT USAGE, SELECT ON SEQUENCE company_vcs_rewind_events_id_seq
    TO hsm_vcs_ledger_owner;
GRANT SELECT ON company_os_agent_file_leases TO hsm_vcs_ledger_owner;
GRANT INSERT ON governance_events TO hsm_vcs_ledger_owner;

-- Dedicated broker lookups remain function-only: the broker login does not
-- receive table SELECT and cannot enumerate another workspace's rewind points.
CREATE OR REPLACE FUNCTION company_vcs_broker_current_workspace_snapshot(
    p_capability_hash TEXT, p_company_id UUID, p_repository_id UUID,
    p_repository_generation BIGINT, p_task_id UUID, p_run_id UUID,
    p_agent_id TEXT, p_workspace_generation BIGINT, p_backend TEXT,
    p_workspace_slug TEXT
) RETURNS TABLE(vcs_commit_id TEXT, vcs_change_id TEXT)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM public.company_vcs_workspace_assert_capability(
        p_capability_hash, p_company_id, p_repository_id,
        p_repository_generation, p_task_id, p_run_id, p_agent_id,
        p_workspace_generation, p_backend, p_workspace_slug
    );
    RETURN QUERY
    SELECT publication.vcs_commit_id, publication.vcs_change_id
      FROM public.company_vcs_broker_publications publication
     WHERE publication.company_id=p_company_id
       AND publication.repository_id=p_repository_id
       AND publication.repository_generation=p_repository_generation
       AND publication.task_id=p_task_id AND publication.run_id=p_run_id
       AND publication.agent_id=p_agent_id
       AND publication.workspace_generation=p_workspace_generation
       AND publication.workspace_slug=p_workspace_slug
       AND publication.backend=p_backend AND publication.state='completed'
     ORDER BY publication.completed_at DESC, publication.request_id DESC
     LIMIT 1;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'completed VCS broker publication is unavailable for rewind';
    END IF;
END;
$$;

CREATE OR REPLACE FUNCTION company_vcs_broker_resolve_rewind(
    p_capability_hash TEXT, p_company_id UUID, p_snapshot_id UUID,
    p_repository_id UUID, p_repository_generation BIGINT,
    p_task_id UUID, p_run_id UUID, p_agent_id TEXT,
    p_workspace_generation BIGINT, p_backend TEXT, p_workspace_slug TEXT
) RETURNS TABLE(
    content_digest TEXT, artifact_key TEXT, vcs_commit_id TEXT,
    vcs_change_id TEXT, phase_boundary TEXT
)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE v_active_leases BIGINT;
BEGIN
    PERFORM public.company_vcs_workspace_assert_capability(
        p_capability_hash, p_company_id, p_repository_id,
        p_repository_generation, p_task_id, p_run_id, p_agent_id,
        p_workspace_generation, p_backend, p_workspace_slug
    );
    SELECT count(*) INTO v_active_leases
      FROM public.company_os_agent_file_leases lease
     WHERE lease.company_id=p_company_id
       AND lease.released_at IS NULL AND lease.expires_at > clock_timestamp()
       AND (lease.run_id=p_run_id OR lease.task_id=p_task_id);
    IF v_active_leases > 0 THEN
        RAISE EXCEPTION 'VCS rewind conflicts with % active shared-workspace lease(s)', v_active_leases;
    END IF;
    RETURN QUERY
    SELECT point.content_digest, point.artifact_key, point.vcs_commit_id,
           point.vcs_change_id, point.phase_boundary
      FROM public.company_vcs_rewind_points point
      JOIN public.company_vcs_workspace_intents intent
        ON intent.company_id=point.company_id
       AND intent.workspace_slug=point.workspace_slug
     WHERE point.company_id=p_company_id AND point.snapshot_id=p_snapshot_id
       AND point.status='active'
       AND point.repository_generation=p_repository_generation
       AND point.workspace_generation=p_workspace_generation
       AND point.task_id=p_task_id AND point.run_id=p_run_id
       AND point.backend=p_backend AND point.workspace_slug=p_workspace_slug
       AND intent.repository_id=p_repository_id AND intent.agent_id=p_agent_id
       AND intent.repository_generation=point.repository_generation
       AND intent.generation=point.workspace_generation
       AND intent.state='completed'
     FOR UPDATE OF point, intent;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'VCS rewind point is unavailable or generation drifted';
    END IF;
END;
$$;

CREATE OR REPLACE FUNCTION company_vcs_broker_complete_rewind(
    p_company_id UUID, p_snapshot_id UUID, p_actor TEXT,
    p_restored_digest TEXT
) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE v_point public.company_vcs_rewind_points%ROWTYPE;
BEGIN
    IF btrim(p_actor)='' THEN
        RAISE EXCEPTION 'VCS rewind receipt actor is required';
    END IF;
    UPDATE public.company_vcs_rewind_points
       SET status='restored', restored_at=now(), restored_by=p_actor
     WHERE company_id=p_company_id AND snapshot_id=p_snapshot_id
       AND status='active' AND content_digest=p_restored_digest
     RETURNING * INTO v_point;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'VCS rewind completion is stale or digest-mismatched';
    END IF;
    INSERT INTO public.company_vcs_rewind_events
        (company_id, snapshot_id, event, evidence)
    VALUES (
        p_company_id, p_snapshot_id, 'restore_completed',
        jsonb_build_object(
            'schema','hsm.company_os.vcs_rewind_event.v1',
            'phase_boundary',v_point.phase_boundary,
            'repository_generation',v_point.repository_generation,
            'workspace_generation',v_point.workspace_generation,
            'content_digest',v_point.content_digest,
            'artifact_key',v_point.artifact_key
        )
    );
    INSERT INTO public.governance_events
        (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
    VALUES (
        p_company_id,p_actor,'vcs_rewind_restore','vcs_rewind_point',
        p_snapshot_id::text,
        jsonb_build_object(
            'schema','hsm.company_os.vcs_rewind_event.v1',
            'phase_boundary',v_point.phase_boundary,
            'repository_generation',v_point.repository_generation,
            'workspace_generation',v_point.workspace_generation,
            'content_digest',v_point.content_digest,
            'artifact_key',v_point.artifact_key
        ),
        'warning','system'
    );
END;
$$;

CREATE OR REPLACE FUNCTION company_vcs_broker_record_rewind(
    p_capability_hash TEXT, p_company_id UUID, p_snapshot_id UUID,
    p_repository_id UUID, p_repository_generation BIGINT,
    p_task_id UUID, p_run_id UUID, p_agent_id TEXT,
    p_workspace_generation BIGINT, p_backend TEXT, p_workspace_slug TEXT,
    p_phase_boundary TEXT, p_content_digest TEXT, p_artifact_key TEXT,
    p_vcs_commit_id TEXT, p_vcs_change_id TEXT
) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE v_rows BIGINT;
BEGIN
    PERFORM public.company_vcs_workspace_assert_capability(
        p_capability_hash, p_company_id, p_repository_id,
        p_repository_generation, p_task_id, p_run_id, p_agent_id,
        p_workspace_generation, p_backend, p_workspace_slug
    );
    INSERT INTO public.company_vcs_rewind_points
        (snapshot_id, company_id, workspace_slug, task_id, run_id,
         phase_boundary, repository_generation, workspace_generation,
         content_digest, artifact_key, backend, vcs_commit_id, vcs_change_id)
    SELECT p_snapshot_id, intent.company_id, intent.workspace_slug,
           intent.task_id, intent.run_id, p_phase_boundary,
           intent.repository_generation, intent.generation,
           p_content_digest, p_artifact_key, intent.backend,
           p_vcs_commit_id, p_vcs_change_id
      FROM public.company_vcs_workspace_intents intent
     WHERE intent.company_id=p_company_id
       AND intent.workspace_slug=p_workspace_slug
       AND intent.repository_id=p_repository_id
       AND intent.repository_generation=p_repository_generation
       AND intent.task_id=p_task_id AND intent.run_id=p_run_id
       AND intent.agent_id=p_agent_id AND intent.generation=p_workspace_generation
       AND intent.backend=p_backend AND intent.state='completed';
    GET DIAGNOSTICS v_rows = ROW_COUNT;
    IF v_rows <> 1 THEN
        RAISE EXCEPTION 'VCS rewind snapshot refused: workspace identity or generation drifted';
    END IF;
    INSERT INTO public.company_vcs_rewind_events
        (company_id, snapshot_id, event, evidence)
    VALUES (
        p_company_id, p_snapshot_id, 'snapshot_recorded',
        jsonb_build_object(
            'schema','hsm.company_os.vcs_rewind_event.v1',
            'phase_boundary',p_phase_boundary,
            'workspace_generation',p_workspace_generation,
            'content_digest',p_content_digest,
            'artifact_key',p_artifact_key
        )
    );
END;
$$;

ALTER FUNCTION company_vcs_broker_current_workspace_snapshot(
    TEXT,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT
) OWNER TO hsm_vcs_ledger_owner;
ALTER FUNCTION company_vcs_broker_resolve_rewind(
    TEXT,UUID,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT
) OWNER TO hsm_vcs_ledger_owner;
ALTER FUNCTION company_vcs_broker_record_rewind(
    TEXT,UUID,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,
    TEXT,TEXT,TEXT,TEXT,TEXT
) OWNER TO hsm_vcs_ledger_owner;
ALTER FUNCTION company_vcs_broker_complete_rewind(UUID,UUID,TEXT,TEXT)
    OWNER TO hsm_vcs_ledger_owner;
REVOKE ALL ON FUNCTION company_vcs_broker_current_workspace_snapshot(
    TEXT,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT
) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_vcs_broker_resolve_rewind(
    TEXT,UUID,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT
) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_vcs_broker_record_rewind(
    TEXT,UUID,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,
    TEXT,TEXT,TEXT,TEXT,TEXT
) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_vcs_broker_complete_rewind(UUID,UUID,TEXT,TEXT)
    FROM PUBLIC;
GRANT EXECUTE ON FUNCTION company_vcs_broker_current_workspace_snapshot(
    TEXT,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT
) TO hsm_vcs_broker;
GRANT EXECUTE ON FUNCTION company_vcs_broker_resolve_rewind(
    TEXT,UUID,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT
) TO hsm_vcs_broker;
GRANT EXECUTE ON FUNCTION company_vcs_broker_record_rewind(
    TEXT,UUID,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,
    TEXT,TEXT,TEXT,TEXT,TEXT
) TO hsm_vcs_broker;
GRANT EXECUTE ON FUNCTION company_vcs_broker_complete_rewind(UUID,UUID,TEXT,TEXT)
    TO hsm_vcs_broker;
