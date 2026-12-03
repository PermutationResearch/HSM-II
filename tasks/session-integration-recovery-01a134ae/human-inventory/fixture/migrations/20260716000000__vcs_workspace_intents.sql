-- Authoritative Company OS coordination for native Git/Jujutsu workspace creation.
-- Filesystem markers are never authority: recovery and destructive compensation
-- require this company-scoped row plus exact registry evidence.

CREATE TABLE IF NOT EXISTS company_vcs_repositories (
    company_id      UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    repository_id   UUID NOT NULL,
    canonical_root  TEXT NOT NULL,
    backend         TEXT NOT NULL,
    root_device     BIGINT NOT NULL,
    root_inode      BIGINT NOT NULL,
    generation      BIGINT NOT NULL DEFAULT 1,
    status          TEXT NOT NULL DEFAULT 'active',
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, repository_id),
    UNIQUE (company_id, repository_id, generation),
    UNIQUE (company_id, canonical_root),
    UNIQUE (company_id, root_device, root_inode),
    CONSTRAINT company_vcs_repositories_backend_chk
        CHECK (backend IN ('git', 'jujutsu')),
    CONSTRAINT company_vcs_repositories_status_chk
        CHECK (status IN ('active', 'revoked')),
    CONSTRAINT company_vcs_repositories_identity_chk CHECK (
        left(canonical_root, 1) = '/'
        AND canonical_root !~ '[[:cntrl:]]'
        AND root_device >= 0
        AND root_inode > 0
        AND generation > 0
    )
);

CREATE UNIQUE INDEX IF NOT EXISTS uq_agent_runs_company_task_id
    ON agent_runs (company_id, task_id, id);

CREATE TABLE IF NOT EXISTS company_vcs_workspace_intents (
    company_id              UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    workspace_slug          TEXT NOT NULL,
    operation_nonce         UUID NOT NULL DEFAULT gen_random_uuid(),
    repository_id           UUID NOT NULL,
    repository_generation   BIGINT NOT NULL,
    repository_root_device  BIGINT NOT NULL,
    repository_root_inode   BIGINT NOT NULL,
    task_id                 UUID NOT NULL,
    run_id                  UUID NOT NULL,
    agent_id                TEXT NOT NULL,
    generation              BIGINT NOT NULL,
    backend                 TEXT NOT NULL,
    state                   TEXT NOT NULL DEFAULT 'pending',
    source_root             TEXT NOT NULL,
    target_root             TEXT NOT NULL,
    repo_store              TEXT NOT NULL,
    repo_store_device       BIGINT NOT NULL,
    repo_store_inode        BIGINT NOT NULL,
    git_target              TEXT,
    git_target_device       BIGINT,
    git_target_inode        BIGINT,
    registry_name           TEXT,
    registry_root           TEXT,
    working_copy_commit_id  TEXT,
    quarantine_root         TEXT,
    last_error_class        TEXT,
    lock_version            BIGINT NOT NULL DEFAULT 0,
    created_at              TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at              TIMESTAMPTZ NOT NULL DEFAULT now(),
    completed_at            TIMESTAMPTZ,
    PRIMARY KEY (company_id, workspace_slug),
    UNIQUE (company_id, operation_nonce),
    UNIQUE (company_id, workspace_slug, operation_nonce),
    CONSTRAINT company_vcs_workspace_intents_task_tenant_fk
        FOREIGN KEY (company_id, task_id)
        REFERENCES tasks (company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_vcs_workspace_intents_run_tenant_fk
        FOREIGN KEY (company_id, run_id)
        REFERENCES agent_runs (company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_vcs_workspace_intents_run_task_fk
        FOREIGN KEY (company_id, task_id, run_id)
        REFERENCES agent_runs (company_id, task_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_vcs_workspace_intents_repository_fk
        FOREIGN KEY (company_id, repository_id, repository_generation)
        REFERENCES company_vcs_repositories
            (company_id, repository_id, generation) ON DELETE RESTRICT,
    CONSTRAINT company_vcs_workspace_intents_backend_chk
        CHECK (backend IN ('git', 'jujutsu')),
    CONSTRAINT company_vcs_workspace_intents_state_chk
        CHECK (state IN ('pending', 'created', 'reconciliation_required', 'compensating', 'completed', 'completed_drift')),
    CONSTRAINT company_vcs_workspace_intents_identity_chk CHECK (
        btrim(workspace_slug) <> ''
        AND btrim(agent_id) <> ''
        AND generation >= 0
        AND repository_generation > 0
        AND repository_root_device >= 0
        AND repository_root_inode > 0
        AND btrim(source_root) <> ''
        AND btrim(target_root) <> ''
        AND btrim(repo_store) <> ''
        AND repo_store_device >= 0
        AND repo_store_inode > 0
    ),
    CONSTRAINT company_vcs_workspace_intents_git_target_shape_chk CHECK (
        (git_target IS NULL AND git_target_device IS NULL AND git_target_inode IS NULL)
        OR (
            git_target IS NOT NULL
            AND btrim(git_target) <> ''
            AND git_target_device IS NOT NULL
            AND git_target_device >= 0
            AND git_target_inode IS NOT NULL
            AND git_target_inode > 0
        )
    ),
    CONSTRAINT company_vcs_workspace_intents_registry_shape_chk CHECK (
        (registry_name IS NULL AND registry_root IS NULL AND working_copy_commit_id IS NULL)
        OR (
            registry_name IS NOT NULL AND btrim(registry_name) <> ''
            AND registry_root IS NOT NULL AND btrim(registry_root) <> ''
            AND working_copy_commit_id IS NOT NULL AND btrim(working_copy_commit_id) <> ''
        )
    ),
    CONSTRAINT company_vcs_workspace_intents_state_registry_chk CHECK (
        (state = 'pending' AND registry_name IS NULL)
        OR (state IN ('created', 'compensating', 'completed', 'completed_drift')
            AND registry_name IS NOT NULL)
        OR state = 'reconciliation_required'
    ),
    CONSTRAINT company_vcs_workspace_intents_completion_shape_chk CHECK (
        (state IN ('completed', 'completed_drift') AND completed_at IS NOT NULL)
        OR (state NOT IN ('completed', 'completed_drift') AND completed_at IS NULL)
    )
);

CREATE INDEX IF NOT EXISTS idx_company_vcs_workspace_intents_reconcile
    ON company_vcs_workspace_intents (company_id, state, updated_at)
    WHERE state IN ('pending', 'created', 'reconciliation_required', 'compensating');

CREATE TABLE IF NOT EXISTS company_vcs_workspace_intent_events (
    company_id       UUID NOT NULL,
    workspace_slug   TEXT NOT NULL,
    sequence         BIGINT NOT NULL,
    operation_nonce  UUID NOT NULL,
    kind             TEXT NOT NULL,
    registry_name    TEXT,
    registry_root    TEXT,
    working_copy_commit_id TEXT,
    quarantine_root  TEXT,
    error_class      TEXT,
    evidence         JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, workspace_slug, sequence),
    CONSTRAINT company_vcs_workspace_intent_events_parent_nonce_fk
        FOREIGN KEY (company_id, workspace_slug, operation_nonce)
        REFERENCES company_vcs_workspace_intents
            (company_id, workspace_slug, operation_nonce)
        ON DELETE CASCADE,
    CONSTRAINT company_vcs_workspace_intent_events_kind_chk CHECK (
        kind IN (
            'intent_created', 'registry_observed', 'workspace_created',
            'reconciliation_required', 'compensation_started',
            'compensation_completed', 'workspace_completed',
            'completed_drift_detected'
        )
    ),
    CONSTRAINT company_vcs_workspace_intent_events_evidence_chk
        CHECK (jsonb_typeof(evidence) = 'object')
);

CREATE TABLE IF NOT EXISTS company_vcs_workspace_capabilities (
    capability_hash       TEXT PRIMARY KEY,
    company_id            UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    repository_id         UUID NOT NULL,
    repository_generation BIGINT NOT NULL,
    task_id               UUID NOT NULL,
    run_id                UUID NOT NULL,
    agent_id              TEXT NOT NULL,
    generation            BIGINT NOT NULL,
    backend               TEXT NOT NULL,
    workspace_slug        TEXT NOT NULL,
    status                TEXT NOT NULL DEFAULT 'active',
    expires_at            TIMESTAMPTZ NOT NULL,
    issued_at             TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_vcs_workspace_capabilities_repository_fk
        FOREIGN KEY (company_id, repository_id, repository_generation)
        REFERENCES company_vcs_repositories
            (company_id, repository_id, generation) ON DELETE RESTRICT,
    CONSTRAINT company_vcs_workspace_capabilities_run_task_fk
        FOREIGN KEY (company_id, task_id, run_id)
        REFERENCES agent_runs (company_id, task_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_vcs_workspace_capabilities_hash_chk
        CHECK (capability_hash ~ '^[0-9a-f]{64}$'),
    CONSTRAINT company_vcs_workspace_capabilities_status_chk
        CHECK (status IN ('active', 'revoked', 'expired')),
    CONSTRAINT company_vcs_workspace_capabilities_backend_chk
        CHECK (backend IN ('git', 'jujutsu')),
    CONSTRAINT company_vcs_workspace_capabilities_identity_chk CHECK (
        repository_generation > 0 AND generation >= 0
        AND btrim(agent_id) <> '' AND btrim(workspace_slug) <> ''
    )
);

CREATE OR REPLACE FUNCTION company_vcs_workspace_intents_enforce_update()
RETURNS TRIGGER AS $$
BEGIN
    IF ROW(
        NEW.company_id, NEW.workspace_slug, NEW.operation_nonce,
        NEW.repository_id, NEW.repository_generation,
        NEW.repository_root_device, NEW.repository_root_inode,
        NEW.task_id, NEW.run_id, NEW.agent_id,
        NEW.generation, NEW.backend, NEW.source_root, NEW.target_root,
        NEW.repo_store, NEW.repo_store_device, NEW.repo_store_inode,
        NEW.git_target, NEW.git_target_device, NEW.git_target_inode,
        NEW.quarantine_root,
        NEW.created_at
    ) IS DISTINCT FROM ROW(
        OLD.company_id, OLD.workspace_slug, OLD.operation_nonce,
        OLD.repository_id, OLD.repository_generation,
        OLD.repository_root_device, OLD.repository_root_inode,
        OLD.task_id, OLD.run_id, OLD.agent_id,
        OLD.generation, OLD.backend, OLD.source_root, OLD.target_root,
        OLD.repo_store, OLD.repo_store_device, OLD.repo_store_inode,
        OLD.git_target, OLD.git_target_device, OLD.git_target_inode,
        OLD.quarantine_root,
        OLD.created_at
    ) THEN
        RAISE EXCEPTION 'Company OS VCS workspace intent identity is immutable';
    END IF;

    IF ROW(NEW.registry_name, NEW.registry_root, NEW.working_copy_commit_id)
       IS DISTINCT FROM
       ROW(OLD.registry_name, OLD.registry_root, OLD.working_copy_commit_id)
       AND NOT (
           OLD.state = 'pending' AND NEW.state = 'created'
       ) THEN
        RAISE EXCEPTION 'Company OS VCS registry evidence is immutable after observation';
    END IF;

    IF NEW.last_error_class IS DISTINCT FROM OLD.last_error_class
       AND NEW.state NOT IN ('reconciliation_required', 'completed_drift') THEN
        RAISE EXCEPTION 'Company OS VCS error evidence requires a reconciliation state';
    END IF;

    IF NEW.state <> OLD.state AND NOT (
        (OLD.state = 'pending' AND NEW.state IN ('created', 'reconciliation_required'))
        OR (OLD.state = 'created' AND NEW.state IN (
            'completed', 'reconciliation_required', 'compensating'
        ))
        OR (OLD.state = 'compensating' AND NEW.state IN (
            'pending', 'reconciliation_required'
        ))
        OR (OLD.state = 'completed' AND NEW.state = 'completed_drift')
    ) THEN
        RAISE EXCEPTION 'illegal Company OS VCS workspace intent transition: % -> %',
            OLD.state, NEW.state;
    END IF;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS trg_company_vcs_workspace_intents_enforce_update
    ON company_vcs_workspace_intents;
CREATE TRIGGER trg_company_vcs_workspace_intents_enforce_update
    BEFORE UPDATE ON company_vcs_workspace_intents
    FOR EACH ROW
    EXECUTE FUNCTION company_vcs_workspace_intents_enforce_update();

CREATE OR REPLACE FUNCTION company_vcs_workspace_intent_events_block_mutation()
RETURNS TRIGGER AS $$
BEGIN
    RAISE EXCEPTION 'company_vcs_workspace_intent_events is append-only; % is not permitted', TG_OP;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS trg_company_vcs_workspace_intent_events_block_mutation
    ON company_vcs_workspace_intent_events;
CREATE TRIGGER trg_company_vcs_workspace_intent_events_block_mutation
    BEFORE UPDATE OR DELETE ON company_vcs_workspace_intent_events
    FOR EACH ROW
    EXECUTE FUNCTION company_vcs_workspace_intent_events_block_mutation();

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_trigger
        WHERE tgrelid = 'company_vcs_workspace_intent_events'::regclass
          AND tgname = 'trg_company_vcs_workspace_intent_events_block_mutation'
          AND NOT tgisinternal
    ) THEN
        RAISE EXCEPTION 'VCS workspace intent event append-only trigger is missing';
    END IF;
END;
$$;

-- VCS ledger writes are capability-scoped through SECURITY DEFINER routines.
-- The application role receives only routine execution; direct table DML is
-- rejected by a current-role guard even when a development database happens
-- to use the migration role for runtime connections. This is deliberately not
-- based on a caller-controlled GUC or session secret.
DO $$
BEGIN
    BEGIN
        IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_vcs_ledger_owner') THEN
            CREATE ROLE hsm_vcs_ledger_owner NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT;
        END IF;
    EXCEPTION WHEN duplicate_object THEN
        NULL;
    END;
    BEGIN
        IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_vcs_ledger_client') THEN
            CREATE ROLE hsm_vcs_ledger_client NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT;
        END IF;
    EXCEPTION WHEN duplicate_object THEN
        NULL;
    END;
    BEGIN
        IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_vcs_broker') THEN
            CREATE ROLE hsm_vcs_broker NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT;
        END IF;
    EXCEPTION WHEN duplicate_object THEN
        NULL;
    END;
    EXECUTE format('GRANT hsm_vcs_ledger_client TO %I', current_user);
    EXECUTE format('GRANT hsm_vcs_broker TO %I', current_user);
END;
$$;

CREATE OR REPLACE FUNCTION company_vcs_workspace_direct_dml_guard()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    IF current_user <> 'hsm_vcs_ledger_owner' THEN
        RAISE EXCEPTION 'direct Company OS VCS ledger DML is not permitted';
    END IF;
    IF TG_OP = 'DELETE' THEN
        RETURN OLD;
    END IF;
    RETURN NEW;
END;
$$;

DROP TRIGGER IF EXISTS trg_company_vcs_workspace_intents_direct_dml
    ON company_vcs_workspace_intents;
CREATE TRIGGER trg_company_vcs_workspace_intents_direct_dml
    BEFORE INSERT OR UPDATE OR DELETE ON company_vcs_workspace_intents
    FOR EACH ROW EXECUTE FUNCTION company_vcs_workspace_direct_dml_guard();

DROP TRIGGER IF EXISTS trg_company_vcs_workspace_events_direct_dml
    ON company_vcs_workspace_intent_events;
CREATE TRIGGER trg_company_vcs_workspace_events_direct_dml
    BEFORE INSERT OR UPDATE OR DELETE ON company_vcs_workspace_intent_events
    FOR EACH ROW EXECUTE FUNCTION company_vcs_workspace_direct_dml_guard();

DROP TRIGGER IF EXISTS trg_company_vcs_repositories_direct_dml
    ON company_vcs_repositories;
CREATE TRIGGER trg_company_vcs_repositories_direct_dml
    BEFORE INSERT OR UPDATE OR DELETE ON company_vcs_repositories
    FOR EACH ROW EXECUTE FUNCTION company_vcs_workspace_direct_dml_guard();

DROP TRIGGER IF EXISTS trg_company_vcs_workspace_capabilities_direct_dml
    ON company_vcs_workspace_capabilities;
CREATE TRIGGER trg_company_vcs_workspace_capabilities_direct_dml
    BEFORE INSERT OR UPDATE OR DELETE ON company_vcs_workspace_capabilities
    FOR EACH ROW EXECUTE FUNCTION company_vcs_workspace_direct_dml_guard();

CREATE OR REPLACE FUNCTION company_vcs_repository_admin_register(
    p_company_id UUID, p_repository_id UUID, p_canonical_root TEXT,
    p_backend TEXT, p_root_device BIGINT, p_root_inode BIGINT,
    p_generation BIGINT
) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    INSERT INTO public.company_vcs_repositories
       (company_id, repository_id, canonical_root, backend,
        root_device, root_inode, generation, status)
    VALUES (p_company_id, p_repository_id, p_canonical_root, p_backend,
            p_root_device, p_root_inode, p_generation, 'active');
END;
$$;

CREATE OR REPLACE FUNCTION company_vcs_workspace_admin_issue_capability(
    p_capability_hash TEXT, p_company_id UUID, p_repository_id UUID,
    p_repository_generation BIGINT, p_task_id UUID, p_run_id UUID,
    p_agent_id TEXT, p_generation BIGINT, p_backend TEXT,
    p_workspace_slug TEXT, p_expires_at TIMESTAMPTZ
) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_expires_at <= clock_timestamp() THEN
        RAISE EXCEPTION 'VCS workspace capability expiry must be in the future';
    END IF;
    INSERT INTO public.company_vcs_workspace_capabilities
       (capability_hash, company_id, repository_id, repository_generation,
        task_id, run_id, agent_id, generation, backend, workspace_slug, expires_at)
    VALUES (p_capability_hash, p_company_id, p_repository_id, p_repository_generation,
            p_task_id, p_run_id, p_agent_id, p_generation, p_backend,
            p_workspace_slug, p_expires_at);
END;
$$;

CREATE OR REPLACE FUNCTION company_vcs_workspace_admin_revoke_capability(
    p_capability_hash TEXT, p_company_id UUID
) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE v_rows BIGINT;
BEGIN
    UPDATE public.company_vcs_workspace_capabilities
       SET status='revoked'
     WHERE capability_hash=p_capability_hash AND company_id=p_company_id
       AND status='active';
    GET DIAGNOSTICS v_rows = ROW_COUNT;
    IF v_rows <> 1 THEN RAISE NO_DATA_FOUND; END IF;
END;
$$;

CREATE OR REPLACE FUNCTION company_vcs_workspace_assert_capability(
    p_capability_hash TEXT, p_company_id UUID, p_repository_id UUID,
    p_repository_generation BIGINT, p_task_id UUID, p_run_id UUID,
    p_agent_id TEXT, p_generation BIGINT, p_backend TEXT,
    p_workspace_slug TEXT
) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM public.company_vcs_workspace_capabilities c
         WHERE c.capability_hash=p_capability_hash
           AND c.company_id=p_company_id
           AND c.repository_id=p_repository_id
           AND c.repository_generation=p_repository_generation
           AND c.task_id=p_task_id AND c.run_id=p_run_id
           AND c.agent_id=p_agent_id AND c.generation=p_generation
           AND c.backend=p_backend AND c.workspace_slug=p_workspace_slug
           AND c.status='active' AND c.expires_at > clock_timestamp()
    ) THEN
        RAISE EXCEPTION 'invalid or expired Company OS VCS workspace capability';
    END IF;
END;
$$;

CREATE OR REPLACE FUNCTION company_vcs_workspace_assert_intent_capability(
    p_capability_hash TEXT, p_company_id UUID, p_workspace_slug TEXT
) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF NOT EXISTS (
        SELECT 1
          FROM public.company_vcs_workspace_intents i
          JOIN public.company_vcs_workspace_capabilities c
            ON c.capability_hash=p_capability_hash
           AND c.company_id=i.company_id
           AND c.repository_id=i.repository_id
           AND c.repository_generation=i.repository_generation
           AND c.task_id=i.task_id AND c.run_id=i.run_id
           AND c.agent_id=i.agent_id AND c.generation=i.generation
           AND c.backend=i.backend AND c.workspace_slug=i.workspace_slug
         WHERE i.company_id=p_company_id AND i.workspace_slug=p_workspace_slug
           AND c.status='active' AND c.expires_at > clock_timestamp()
    ) THEN
        RAISE EXCEPTION 'invalid or expired Company OS VCS workspace capability';
    END IF;
END;
$$;

CREATE OR REPLACE FUNCTION company_vcs_workspace_ensure_intent(
    p_company_id UUID, p_workspace_slug TEXT, p_repository_id UUID,
    p_repository_generation BIGINT, p_repository_root_device BIGINT,
    p_repository_root_inode BIGINT, p_task_id UUID, p_run_id UUID,
    p_agent_id TEXT, p_generation BIGINT, p_backend TEXT, p_source_root TEXT,
    p_target_root TEXT, p_repo_store TEXT, p_repo_store_device BIGINT,
    p_repo_store_inode BIGINT, p_git_target TEXT,
    p_git_target_device BIGINT, p_git_target_inode BIGINT,
    p_capability_hash TEXT
) RETURNS UUID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_nonce UUID;
BEGIN
    PERFORM public.company_vcs_workspace_assert_capability(
        p_capability_hash, p_company_id, p_repository_id,
        p_repository_generation, p_task_id, p_run_id, p_agent_id,
        p_generation, p_backend, p_workspace_slug
    );
    INSERT INTO public.company_vcs_workspace_intents
       (company_id, workspace_slug, repository_id, repository_generation,
        repository_root_device, repository_root_inode, task_id, run_id, agent_id,
        generation, backend, source_root, target_root, repo_store,
        repo_store_device, repo_store_inode, git_target,
        git_target_device, git_target_inode)
    VALUES (p_company_id,p_workspace_slug,p_repository_id,p_repository_generation,
            p_repository_root_device,p_repository_root_inode,p_task_id,p_run_id,p_agent_id,
            p_generation,p_backend,p_source_root,p_target_root,p_repo_store,
            p_repo_store_device,p_repo_store_inode,p_git_target,
            p_git_target_device,p_git_target_inode)
    ON CONFLICT (company_id, workspace_slug) DO UPDATE SET
      lock_version=company_vcs_workspace_intents.lock_version + 1,
      updated_at=now()
    WHERE company_vcs_workspace_intents.repository_id=EXCLUDED.repository_id
      AND company_vcs_workspace_intents.repository_generation=EXCLUDED.repository_generation
      AND company_vcs_workspace_intents.repository_root_device=EXCLUDED.repository_root_device
      AND company_vcs_workspace_intents.repository_root_inode=EXCLUDED.repository_root_inode
      AND company_vcs_workspace_intents.backend=EXCLUDED.backend
      AND company_vcs_workspace_intents.task_id=EXCLUDED.task_id
      AND company_vcs_workspace_intents.run_id=EXCLUDED.run_id
      AND company_vcs_workspace_intents.agent_id=EXCLUDED.agent_id
      AND company_vcs_workspace_intents.generation=EXCLUDED.generation
      AND company_vcs_workspace_intents.source_root=EXCLUDED.source_root
      AND company_vcs_workspace_intents.target_root=EXCLUDED.target_root
      AND company_vcs_workspace_intents.repo_store=EXCLUDED.repo_store
      AND company_vcs_workspace_intents.repo_store_device=EXCLUDED.repo_store_device
      AND company_vcs_workspace_intents.repo_store_inode=EXCLUDED.repo_store_inode
      AND company_vcs_workspace_intents.git_target IS NOT DISTINCT FROM EXCLUDED.git_target
      AND company_vcs_workspace_intents.git_target_device IS NOT DISTINCT FROM EXCLUDED.git_target_device
      AND company_vcs_workspace_intents.git_target_inode IS NOT DISTINCT FROM EXCLUDED.git_target_inode
    RETURNING operation_nonce INTO v_nonce;
    IF v_nonce IS NULL THEN
        RAISE EXCEPTION 'conflicting Company OS VCS workspace intent';
    END IF;
    INSERT INTO public.company_vcs_workspace_intent_events
       (company_id, workspace_slug, sequence, operation_nonce, kind, evidence)
    SELECT i.company_id, i.workspace_slug,
           COALESCE((SELECT MAX(e.sequence) + 1
                     FROM public.company_vcs_workspace_intent_events e
                     WHERE e.company_id=i.company_id AND e.workspace_slug=i.workspace_slug), 1),
           i.operation_nonce, 'intent_created',
           '{"schema":"hsm.company_os.vcs_workspace_intent_event.v1"}'::jsonb
    FROM public.company_vcs_workspace_intents i
    WHERE i.company_id=p_company_id AND i.workspace_slug=p_workspace_slug;
    RETURN v_nonce;
END;
$$;

CREATE OR REPLACE FUNCTION company_vcs_workspace_record_registry(
    p_company_id UUID, p_workspace_slug TEXT, p_registry_name TEXT,
    p_registry_root TEXT, p_working_copy_commit_id TEXT,
    p_capability_hash TEXT
) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE v_rows BIGINT;
BEGIN
    PERFORM public.company_vcs_workspace_assert_intent_capability(
        p_capability_hash, p_company_id, p_workspace_slug
    );
    UPDATE public.company_vcs_workspace_intents
       SET state='created', registry_name=p_registry_name, registry_root=p_registry_root,
           working_copy_commit_id=p_working_copy_commit_id,
           lock_version=lock_version+1, updated_at=now()
     WHERE company_id=p_company_id AND workspace_slug=p_workspace_slug
       AND (
           state = 'pending'
           OR (
               state = 'created'
               AND registry_name=p_registry_name
               AND registry_root=p_registry_root
               AND working_copy_commit_id=p_working_copy_commit_id
           )
       );
    GET DIAGNOSTICS v_rows = ROW_COUNT;
    IF v_rows <> 1 THEN RAISE NO_DATA_FOUND; END IF;
    INSERT INTO public.company_vcs_workspace_intent_events
       (company_id, workspace_slug, sequence, operation_nonce, kind,
        registry_name, registry_root, working_copy_commit_id, evidence)
    SELECT i.company_id, i.workspace_slug,
           COALESCE((SELECT MAX(e.sequence) + 1 FROM public.company_vcs_workspace_intent_events e
                     WHERE e.company_id=i.company_id AND e.workspace_slug=i.workspace_slug), 1),
           i.operation_nonce, 'registry_observed', p_registry_name, p_registry_root,
           p_working_copy_commit_id,
           '{"schema":"hsm.company_os.vcs_workspace_intent_event.v1"}'::jsonb
      FROM public.company_vcs_workspace_intents i
     WHERE i.company_id=p_company_id AND i.workspace_slug=p_workspace_slug;
END;
$$;

CREATE OR REPLACE FUNCTION company_vcs_workspace_mark_reconciliation(
    p_company_id UUID, p_workspace_slug TEXT, p_error_class TEXT,
    p_capability_hash TEXT
) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE v_rows BIGINT;
BEGIN
    PERFORM public.company_vcs_workspace_assert_intent_capability(
        p_capability_hash, p_company_id, p_workspace_slug
    );
    UPDATE public.company_vcs_workspace_intents
       SET state='reconciliation_required', last_error_class=p_error_class,
           lock_version=lock_version+1, updated_at=now(), completed_at=NULL
     WHERE company_id=p_company_id AND workspace_slug=p_workspace_slug AND state <> 'completed';
    GET DIAGNOSTICS v_rows = ROW_COUNT;
    IF v_rows <> 1 THEN RAISE NO_DATA_FOUND; END IF;
    INSERT INTO public.company_vcs_workspace_intent_events
       (company_id, workspace_slug, sequence, operation_nonce, kind,
        registry_name, registry_root, working_copy_commit_id, error_class, evidence)
    SELECT i.company_id, i.workspace_slug,
           COALESCE((SELECT MAX(e.sequence) + 1 FROM public.company_vcs_workspace_intent_events e
                     WHERE e.company_id=i.company_id AND e.workspace_slug=i.workspace_slug), 1),
           i.operation_nonce, 'reconciliation_required', i.registry_name, i.registry_root,
           i.working_copy_commit_id, p_error_class,
           '{"schema":"hsm.company_os.vcs_workspace_intent_event.v1"}'::jsonb
      FROM public.company_vcs_workspace_intents i
     WHERE i.company_id=p_company_id AND i.workspace_slug=p_workspace_slug;
END;
$$;

CREATE OR REPLACE FUNCTION company_vcs_workspace_mark_completed_drift(
    p_company_id UUID, p_workspace_slug TEXT, p_error_class TEXT,
    p_capability_hash TEXT
) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE v_rows BIGINT;
BEGIN
    PERFORM public.company_vcs_workspace_assert_intent_capability(
        p_capability_hash, p_company_id, p_workspace_slug
    );
    UPDATE public.company_vcs_workspace_intents
       SET state='completed_drift', last_error_class=p_error_class,
           lock_version=lock_version+1, updated_at=now()
     WHERE company_id=p_company_id AND workspace_slug=p_workspace_slug AND state='completed';
    GET DIAGNOSTICS v_rows = ROW_COUNT;
    IF v_rows <> 1 THEN RAISE NO_DATA_FOUND; END IF;
    INSERT INTO public.company_vcs_workspace_intent_events
       (company_id, workspace_slug, sequence, operation_nonce, kind,
        registry_name, registry_root, working_copy_commit_id, error_class, evidence)
    SELECT i.company_id, i.workspace_slug,
           COALESCE((SELECT MAX(e.sequence) + 1 FROM public.company_vcs_workspace_intent_events e
                     WHERE e.company_id=i.company_id AND e.workspace_slug=i.workspace_slug), 1),
           i.operation_nonce, 'completed_drift_detected', i.registry_name, i.registry_root,
           i.working_copy_commit_id, p_error_class,
           '{"schema":"hsm.company_os.vcs_workspace_intent_event.v1"}'::jsonb
      FROM public.company_vcs_workspace_intents i
     WHERE i.company_id=p_company_id AND i.workspace_slug=p_workspace_slug;
END;
$$;

CREATE OR REPLACE FUNCTION company_vcs_workspace_complete(
    p_company_id UUID, p_workspace_slug TEXT, p_target_root TEXT,
    p_capability_hash TEXT
) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE v_rows BIGINT;
BEGIN
    PERFORM public.company_vcs_workspace_assert_intent_capability(
        p_capability_hash, p_company_id, p_workspace_slug
    );
    UPDATE public.company_vcs_workspace_intents
       SET state='completed', completed_at=now(), lock_version=lock_version+1, updated_at=now()
     WHERE company_id=p_company_id AND workspace_slug=p_workspace_slug AND state='created'
       AND registry_name=p_workspace_slug AND registry_root=p_target_root
       AND working_copy_commit_id IS NOT NULL;
    GET DIAGNOSTICS v_rows = ROW_COUNT;
    IF v_rows <> 1 THEN RAISE NO_DATA_FOUND; END IF;
    INSERT INTO public.company_vcs_workspace_intent_events
       (company_id, workspace_slug, sequence, operation_nonce, kind, evidence)
    SELECT i.company_id, i.workspace_slug,
           COALESCE((SELECT MAX(e.sequence) + 1 FROM public.company_vcs_workspace_intent_events e
                     WHERE e.company_id=i.company_id AND e.workspace_slug=i.workspace_slug), 1),
           i.operation_nonce, 'workspace_completed',
           '{"schema":"hsm.company_os.vcs_workspace_intent_event.v1"}'::jsonb
      FROM public.company_vcs_workspace_intents i
     WHERE i.company_id=p_company_id AND i.workspace_slug=p_workspace_slug;
END;
$$;

GRANT SELECT, INSERT, UPDATE, DELETE ON company_vcs_workspace_intents,
    company_vcs_workspace_intent_events,
    company_vcs_repositories,
    company_vcs_workspace_capabilities TO hsm_vcs_ledger_owner;
ALTER FUNCTION company_vcs_workspace_direct_dml_guard() OWNER TO hsm_vcs_ledger_owner;
ALTER FUNCTION company_vcs_repository_admin_register(UUID,UUID,TEXT,TEXT,BIGINT,BIGINT,BIGINT) OWNER TO hsm_vcs_ledger_owner;
ALTER FUNCTION company_vcs_workspace_admin_issue_capability(TEXT,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,TIMESTAMPTZ) OWNER TO hsm_vcs_ledger_owner;
ALTER FUNCTION company_vcs_workspace_admin_revoke_capability(TEXT,UUID) OWNER TO hsm_vcs_ledger_owner;
ALTER FUNCTION company_vcs_workspace_assert_capability(TEXT,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT) OWNER TO hsm_vcs_ledger_owner;
ALTER FUNCTION company_vcs_workspace_assert_intent_capability(TEXT,UUID,TEXT) OWNER TO hsm_vcs_ledger_owner;
ALTER FUNCTION company_vcs_workspace_ensure_intent(UUID,TEXT,UUID,BIGINT,BIGINT,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,TEXT,TEXT,BIGINT,BIGINT,TEXT,BIGINT,BIGINT,TEXT) OWNER TO hsm_vcs_ledger_owner;
ALTER FUNCTION company_vcs_workspace_record_registry(UUID,TEXT,TEXT,TEXT,TEXT,TEXT) OWNER TO hsm_vcs_ledger_owner;
ALTER FUNCTION company_vcs_workspace_mark_reconciliation(UUID,TEXT,TEXT,TEXT) OWNER TO hsm_vcs_ledger_owner;
ALTER FUNCTION company_vcs_workspace_mark_completed_drift(UUID,TEXT,TEXT,TEXT) OWNER TO hsm_vcs_ledger_owner;
ALTER FUNCTION company_vcs_workspace_complete(UUID,TEXT,TEXT,TEXT) OWNER TO hsm_vcs_ledger_owner;

REVOKE ALL ON FUNCTION company_vcs_workspace_ensure_intent(UUID,TEXT,UUID,BIGINT,BIGINT,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,TEXT,TEXT,BIGINT,BIGINT,TEXT,BIGINT,BIGINT,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_vcs_workspace_record_registry(UUID,TEXT,TEXT,TEXT,TEXT,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_vcs_workspace_mark_reconciliation(UUID,TEXT,TEXT,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_vcs_workspace_mark_completed_drift(UUID,TEXT,TEXT,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_vcs_workspace_complete(UUID,TEXT,TEXT,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_vcs_repository_admin_register(UUID,UUID,TEXT,TEXT,BIGINT,BIGINT,BIGINT) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_vcs_workspace_admin_issue_capability(TEXT,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,TIMESTAMPTZ) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_vcs_workspace_admin_revoke_capability(TEXT,UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_vcs_workspace_assert_capability(TEXT,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_vcs_workspace_assert_intent_capability(TEXT,UUID,TEXT) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION company_vcs_workspace_ensure_intent(UUID,TEXT,UUID,BIGINT,BIGINT,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,TEXT,TEXT,BIGINT,BIGINT,TEXT,BIGINT,BIGINT,TEXT) TO hsm_vcs_ledger_client;
GRANT EXECUTE ON FUNCTION company_vcs_workspace_record_registry(UUID,TEXT,TEXT,TEXT,TEXT,TEXT) TO hsm_vcs_ledger_client;
GRANT EXECUTE ON FUNCTION company_vcs_workspace_mark_reconciliation(UUID,TEXT,TEXT,TEXT) TO hsm_vcs_ledger_client;
GRANT EXECUTE ON FUNCTION company_vcs_workspace_mark_completed_drift(UUID,TEXT,TEXT,TEXT) TO hsm_vcs_ledger_client;
GRANT EXECUTE ON FUNCTION company_vcs_workspace_complete(UUID,TEXT,TEXT,TEXT) TO hsm_vcs_ledger_client;
GRANT EXECUTE ON FUNCTION company_vcs_repository_admin_register(UUID,UUID,TEXT,TEXT,BIGINT,BIGINT,BIGINT) TO hsm_admin;
GRANT EXECUTE ON FUNCTION company_vcs_workspace_admin_issue_capability(TEXT,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT,TIMESTAMPTZ) TO hsm_admin;
GRANT EXECUTE ON FUNCTION company_vcs_workspace_admin_revoke_capability(TEXT,UUID) TO hsm_admin;
GRANT EXECUTE ON FUNCTION company_vcs_workspace_assert_capability(TEXT,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT) TO hsm_vcs_broker;
