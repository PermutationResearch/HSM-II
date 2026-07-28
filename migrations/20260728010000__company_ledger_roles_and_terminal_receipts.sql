-- Company OS least-privilege database lanes and tamper-evident terminal receipts.
--
-- CLUSTER PREREQUISITE (deliberately outside a transactional migration): an
-- administrator must provision the five NOLOGIN capability roles and grant the
-- migration LOGIN principal exactly hsm_company_migration_owner.  This file
-- never creates cluster-global roles and never grants its invoker authority.

DO $$
DECLARE
    role_name TEXT;
    sqlx_fixture BOOLEAN := current_database() LIKE '\_sqlx\_test\_%' ESCAPE '\'
        AND EXISTS (SELECT 1 FROM pg_roles WHERE rolname=current_user AND rolsuper);
BEGIN
    -- `#[sqlx::test]` creates disposable databases but shares one PostgreSQL
    -- cluster. Provision the same safe NOLOGIN capabilities once under a
    -- cluster advisory lock so the ordinary migration-backed regression suite
    -- can run. Non-disposable databases still require operator provisioning.
    IF sqlx_fixture THEN
        PERFORM pg_advisory_xact_lock(hashtext('hsm_company_sqlx_capability_roles'));
        FOREACH role_name IN ARRAY ARRAY[
            'hsm_company_migration_owner', 'hsm_company_runtime',
            'hsm_company_executor', 'hsm_company_reconciler',
            'hsm_company_readonly'
        ] LOOP
            IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname=role_name) THEN
                EXECUTE format(
                    'CREATE ROLE %I NOLOGIN NOSUPERUSER NOCREATEROLE NOCREATEDB NOREPLICATION NOBYPASSRLS',
                    role_name
                );
            END IF;
        END LOOP;
    END IF;
    FOREACH role_name IN ARRAY ARRAY[
        'hsm_company_migration_owner', 'hsm_company_runtime',
        'hsm_company_executor', 'hsm_company_reconciler',
        'hsm_company_readonly'
    ] LOOP
        IF NOT EXISTS (
            SELECT 1 FROM pg_roles
            WHERE rolname=role_name AND NOT rolcanlogin AND NOT rolsuper
              AND NOT rolcreaterole AND NOT rolcreatedb AND NOT rolreplication
              AND NOT rolbypassrls
        ) THEN
            RAISE EXCEPTION 'required safe NOLOGIN capability role % is not provisioned', role_name;
        END IF;
    END LOOP;
    IF current_user <> 'hsm_company_migration_owner' AND NOT sqlx_fixture THEN
        RAISE EXCEPTION 'migration must execute with SET ROLE hsm_company_migration_owner (current_user=%)', current_user;
    END IF;
END $$;

CREATE TABLE company_terminal_receipt_heads (
    company_id UUID PRIMARY KEY REFERENCES companies(id) ON DELETE CASCADE,
    last_sequence BIGINT NOT NULL DEFAULT 0 CHECK (last_sequence >= 0),
    last_receipt_hash TEXT NOT NULL DEFAULT repeat('0', 64)
        CHECK (last_receipt_hash ~ '^[0-9a-f]{64}$'),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);

CREATE TABLE company_terminal_receipts (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    sequence BIGINT NOT NULL CHECK (sequence > 0),
    task_id UUID NOT NULL,
    run_id UUID,
    terminal_generation BIGINT NOT NULL CHECK (terminal_generation >= 0),
    terminal_state TEXT NOT NULL CHECK (terminal_state IN ('done', 'closed')),
    receipt_kind TEXT NOT NULL CHECK (receipt_kind IN ('terminal_settled', 'terminal_rewritten')),
    previous_hash TEXT NOT NULL CHECK (previous_hash ~ '^[0-9a-f]{64}$'),
    receipt_hash TEXT NOT NULL CHECK (receipt_hash ~ '^[0-9a-f]{64}$'),
    payload JSONB NOT NULL,
    -- created_at is observation metadata, explicitly non-authoritative because
    -- restoring timestamps must not invalidate otherwise canonical evidence.
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE (company_id, sequence),
    UNIQUE (company_id, receipt_hash),
    CONSTRAINT company_terminal_receipt_task_fk
        FOREIGN KEY (company_id, task_id) REFERENCES tasks(company_id, id),
    CONSTRAINT company_terminal_receipt_run_fk
        FOREIGN KEY (company_id, run_id) REFERENCES agent_runs(company_id, id)
);

CREATE INDEX idx_company_terminal_receipts_task
    ON company_terminal_receipts(company_id, task_id, terminal_generation DESC);

CREATE OR REPLACE FUNCTION company_terminal_receipt_hash(
    p_id UUID, p_company_id UUID, p_sequence BIGINT, p_task_id UUID,
    p_run_id UUID, p_terminal_generation BIGINT, p_terminal_state TEXT,
    p_receipt_kind TEXT, p_previous_hash TEXT, p_payload JSONB
) RETURNS TEXT
LANGUAGE sql IMMUTABLE
SET search_path = pg_catalog, public
RETURN encode(sha256(convert_to(jsonb_build_object(
    'id',p_id, 'company_id',p_company_id, 'sequence',p_sequence,
    'task_id',p_task_id, 'run_id',p_run_id,
    'terminal_generation',p_terminal_generation,
    'terminal_state',p_terminal_state, 'receipt_kind',p_receipt_kind,
    'previous_hash',p_previous_hash, 'payload',p_payload
)::text, 'UTF8')), 'hex');

CREATE OR REPLACE FUNCTION company_terminal_receipts_forbid_mutation()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
BEGIN
    IF TG_OP='DELETE' AND NOT EXISTS (
        SELECT 1 FROM public.companies WHERE id=OLD.company_id
    ) THEN RETURN OLD; END IF;
    RAISE EXCEPTION USING ERRCODE='42501',
        MESSAGE='terminal receipts are append-only; use audited restore/recovery';
END $$;

CREATE TRIGGER company_terminal_receipts_append_only
BEFORE UPDATE OR DELETE ON company_terminal_receipts
FOR EACH ROW EXECUTE FUNCTION company_terminal_receipts_forbid_mutation();

CREATE OR REPLACE FUNCTION company_append_terminal_receipt()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE
    head_sequence BIGINT; head_hash TEXT; next_sequence BIGINT;
    next_id UUID := gen_random_uuid(); next_payload JSONB;
    next_hash TEXT; next_kind TEXT;
BEGIN
    IF NEW.state NOT IN ('done','closed')
       OR (OLD.state IN ('done','closed') AND NEW.state=OLD.state) THEN
        RETURN NEW;
    END IF;
    INSERT INTO public.company_terminal_receipt_heads(company_id)
    VALUES (NEW.company_id) ON CONFLICT (company_id) DO NOTHING;
    SELECT last_sequence,last_receipt_hash INTO STRICT head_sequence,head_hash
      FROM public.company_terminal_receipt_heads
     WHERE company_id=NEW.company_id FOR UPDATE;
    next_sequence := head_sequence+1;
    next_kind := CASE WHEN OLD.state IN ('done','closed')
                      THEN 'terminal_rewritten' ELSE 'terminal_settled' END;
    next_payload := jsonb_build_object(
        'schema','company_os.terminal_receipt.v2',
        'from_state',OLD.state,
        'outbox_operation_id',(
            SELECT operation.id FROM public.company_bead_outbox_operations operation
             WHERE operation.company_id=NEW.company_id AND operation.task_id=NEW.id
               AND operation.operation='close'
               AND operation.run_id IS NOT DISTINCT FROM NEW.terminal_run_id
               AND operation.status='applied'
             ORDER BY operation.updated_at DESC,operation.id DESC LIMIT 1
        )
    );
    next_hash := public.company_terminal_receipt_hash(
        next_id,NEW.company_id,next_sequence,NEW.id,NEW.terminal_run_id,
        NEW.terminal_generation,NEW.state,next_kind,head_hash,next_payload
    );
    INSERT INTO public.company_terminal_receipts(
        id,company_id,sequence,task_id,run_id,terminal_generation,
        terminal_state,receipt_kind,previous_hash,receipt_hash,payload
    ) VALUES (
        next_id,NEW.company_id,next_sequence,NEW.id,NEW.terminal_run_id,
        NEW.terminal_generation,NEW.state,next_kind,head_hash,next_hash,next_payload
    );
    UPDATE public.company_terminal_receipt_heads
       SET last_sequence=next_sequence,last_receipt_hash=next_hash,
           updated_at=clock_timestamp() WHERE company_id=NEW.company_id;
    INSERT INTO public.governance_events(
        company_id,actor,action,subject_type,subject_id,payload,severity,origin
    ) VALUES (
        NEW.company_id,'database:settlement-trigger','terminal_receipt_appended',
        'task',NEW.id::text,jsonb_build_object(
            'schema','company_os.terminal_receipt_pointer.v2',
            'receipt_id',next_id,'sequence',next_sequence,
            'receipt_hash',next_hash,'terminal_generation',NEW.terminal_generation
        ),'info','system'
    );
    RETURN NEW;
END $$;

CREATE TRIGGER company_tasks_append_terminal_receipt
AFTER UPDATE OF state ON tasks FOR EACH ROW
EXECUTE FUNCTION company_append_terminal_receipt();

CREATE OR REPLACE FUNCTION company_verify_terminal_receipt_chain(target_company_id UUID)
RETURNS TABLE(valid BOOLEAN,checked_count BIGINT,first_bad_sequence BIGINT,expected_head_hash TEXT)
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE
    receipt RECORD; prior_hash TEXT := repeat('0',64); computed_hash TEXT;
    count_checked BIGINT := 0; bad_sequence BIGINT := NULL;
    stored_head TEXT; stored_sequence BIGINT;
BEGIN
    FOR receipt IN SELECT id,company_id,sequence,task_id,run_id,
                          terminal_generation,terminal_state,receipt_kind,
                          previous_hash,receipt_hash,payload
                     FROM public.company_terminal_receipts
                    WHERE company_id=target_company_id ORDER BY sequence
    LOOP
        computed_hash := public.company_terminal_receipt_hash(
            receipt.id,receipt.company_id,receipt.sequence,receipt.task_id,
            receipt.run_id,receipt.terminal_generation,receipt.terminal_state,
            receipt.receipt_kind,receipt.previous_hash,receipt.payload
        );
        count_checked := count_checked+1;
        IF receipt.previous_hash<>prior_hash OR receipt.receipt_hash<>computed_hash THEN
            bad_sequence:=receipt.sequence; EXIT;
        END IF;
        prior_hash:=receipt.receipt_hash;
    END LOOP;
    SELECT last_sequence,last_receipt_hash INTO stored_sequence,stored_head
      FROM public.company_terminal_receipt_heads WHERE company_id=target_company_id;
    IF NOT FOUND THEN stored_sequence:=0; stored_head:=repeat('0',64); END IF;
    IF bad_sequence IS NULL AND
       (stored_sequence<>count_checked OR stored_head<>prior_hash) THEN
        bad_sequence:=count_checked+1;
    END IF;
    RETURN QUERY SELECT bad_sequence IS NULL,count_checked,bad_sequence,stored_head;
END $$;

-- A signed transaction-scoped tenant context. Custom GUCs are caller-writable,
-- so policies accept one only when its owner-only signature binds tenant,
-- session_user, backend, and transaction ID. Session-scoped spoofing fails.
CREATE TABLE company_tenant_context_guard (
    singleton BOOLEAN PRIMARY KEY DEFAULT TRUE CHECK (singleton),
    signing_secret UUID NOT NULL DEFAULT gen_random_uuid()
);
INSERT INTO company_tenant_context_guard(singleton) VALUES (TRUE);
REVOKE ALL ON company_tenant_context_guard FROM PUBLIC;

CREATE OR REPLACE FUNCTION app_current_company_id()
RETURNS UUID LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE raw_company TEXT; raw_xid TEXT; supplied_signature TEXT;
        secret UUID; expected_signature TEXT;
BEGIN
    raw_company:=current_setting('app.current_company_id',true);
    raw_xid:=current_setting('app.current_company_xid',true);
    supplied_signature:=current_setting('app.current_company_signature',true);
    IF raw_company IS NULL OR raw_xid IS NULL OR supplied_signature IS NULL
       OR raw_xid<>pg_current_xact_id()::text THEN RETURN NULL; END IF;
    SELECT signing_secret INTO STRICT secret FROM public.company_tenant_context_guard
     WHERE singleton;
    expected_signature:=encode(sha256(convert_to(
        secret::text||E'\x1f'||raw_company||E'\x1f'||session_user||E'\x1f'||
        raw_xid||E'\x1f'||pg_backend_pid()::text,'UTF8')),'hex');
    IF supplied_signature<>expected_signature THEN RETURN NULL; END IF;
    RETURN raw_company::uuid;
EXCEPTION WHEN OTHERS THEN RETURN NULL;
END $$;

CREATE OR REPLACE FUNCTION company_set_tenant_context(p_company_id UUID)
RETURNS VOID LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE secret UUID; xid TEXT; signature TEXT;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM public.companies WHERE id=p_company_id) THEN
        RAISE EXCEPTION USING ERRCODE='22023', MESSAGE='unknown Company OS tenant';
    END IF;
    SELECT signing_secret INTO STRICT secret FROM public.company_tenant_context_guard
     WHERE singleton;
    xid:=pg_current_xact_id()::text;
    signature:=encode(sha256(convert_to(
        secret::text||E'\x1f'||p_company_id::text||E'\x1f'||session_user||E'\x1f'||
        xid||E'\x1f'||pg_backend_pid()::text,'UTF8')),'hex');
    PERFORM set_config('app.current_company_id',p_company_id::text,true);
    PERFORM set_config('app.current_company_xid',xid,true);
    PERFORM set_config('app.current_company_signature',signature,true);
END $$;

-- Principal authentication is a constrained capability rather than raw token
-- table DML. Runtime requests retain the last-used stamp; read-only requests
-- can verify the same identity without mutating the ledger. A caller cannot
-- use the boolean switch to smuggle writes through a read-only connection.
CREATE OR REPLACE FUNCTION company_authenticate_principal_token(
    p_company_id UUID,p_token_hash TEXT,p_stamp_usage BOOLEAN
) RETURNS TABLE(token_id UUID,principal TEXT)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE bound_company_id UUID; matched BIGINT;
BEGIN
    bound_company_id:=app_current_company_id();
    IF bound_company_id IS NOT NULL AND bound_company_id IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch';
    END IF;
    IF p_token_hash IS NULL OR p_token_hash!~'^[0-9a-f]{64}$' THEN
        RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='invalid principal token hash';
    END IF;
    IF p_stamp_usage AND NOT (
        pg_has_role(session_user,'hsm_company_runtime','MEMBER')
        OR pg_has_role(session_user,'hsm_company_migration_owner','MEMBER')
        OR EXISTS (SELECT 1 FROM pg_catalog.pg_roles
                    WHERE rolname=session_user AND rolsuper)
    ) THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='runtime capability required to stamp principal token use';
    END IF;
    IF p_stamp_usage THEN
        RETURN QUERY
        WITH identity AS (
            SELECT agent.id,'company_agent'::TEXT AS principal_kind,
                   agent.name AS current_name
              FROM public.company_agents agent
             WHERE agent.company_id=p_company_id AND agent.status='active'
            UNION ALL
            SELECT binding.id,'agent_binding'::TEXT,binding.label
              FROM public.agent_bindings binding
             WHERE binding.company_id=p_company_id AND binding.status='active'
        )
        UPDATE public.company_principal_tokens token
           SET last_used_at=clock_timestamp(),principal=identity.current_name
          FROM identity
         WHERE token.company_id=p_company_id AND token.token_hash=p_token_hash
           AND token.status='active'
           AND (token.expires_at IS NULL OR token.expires_at>clock_timestamp())
           AND token.principal_id=identity.id
           AND token.principal_kind=identity.principal_kind
        RETURNING token.id,token.principal;
        GET DIAGNOSTICS matched=ROW_COUNT;
    ELSE
        RETURN QUERY
        WITH identity AS (
            SELECT agent.id,'company_agent'::TEXT AS principal_kind,
                   agent.name AS current_name
              FROM public.company_agents agent
             WHERE agent.company_id=p_company_id AND agent.status='active'
            UNION ALL
            SELECT binding.id,'agent_binding'::TEXT,binding.label
              FROM public.agent_bindings binding
             WHERE binding.company_id=p_company_id AND binding.status='active'
        )
        SELECT token.id,identity.current_name
          FROM public.company_principal_tokens token
          JOIN identity ON identity.id=token.principal_id
                       AND identity.principal_kind=token.principal_kind
         WHERE token.company_id=p_company_id AND token.token_hash=p_token_hash
           AND token.status='active'
           AND (token.expires_at IS NULL OR token.expires_at>clock_timestamp());
        GET DIAGNOSTICS matched=ROW_COUNT;
    END IF;
    IF matched=1 AND bound_company_id IS NULL THEN
        PERFORM public.company_set_tenant_context(p_company_id);
    END IF;
END $$;

-- Break-glass routes receive only a task UUID. Resolve its tenant before RLS
-- context exists, but only when the presented token is the active owner/admin
-- credential for that exact task tenant. This reveals no cross-tenant task
-- identity to an unauthenticated caller and grants no table access.
CREATE OR REPLACE FUNCTION company_resolve_task_company_for_token(
    p_task_id UUID,p_token_hash TEXT
) RETURNS UUID
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE resolved_company_id UUID;
BEGIN
    IF NOT (
        pg_has_role(session_user,'hsm_company_runtime','MEMBER')
        OR pg_has_role(session_user,'hsm_company_migration_owner','MEMBER')
        OR EXISTS (SELECT 1 FROM pg_catalog.pg_roles
                    WHERE rolname=session_user AND rolsuper)
    ) THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='runtime capability required to resolve task tenant';
    END IF;
    IF p_token_hash IS NULL OR p_token_hash!~'^[0-9a-f]{64}$' THEN
        RETURN NULL;
    END IF;
    SELECT task.company_id INTO resolved_company_id
      FROM public.tasks task
      JOIN public.company_principal_tokens token
        ON token.company_id=task.company_id AND token.token_hash=p_token_hash
      JOIN public.company_agents agent
        ON agent.company_id=token.company_id AND agent.id=token.principal_id
     WHERE task.id=p_task_id
       AND token.principal_kind='company_agent' AND token.status='active'
       AND (token.expires_at IS NULL OR token.expires_at>clock_timestamp())
       AND agent.status='active' AND agent.name=token.principal
       AND lower(agent.role) IN ('owner','admin');
    RETURN resolved_company_id;
END $$;

-- Replace staged policies only on the authority ledgers that every live lane
-- reaches through a tenant-bound constrained API. Ordinary Company OS CRUD
-- tables retain their established explicit-company predicates; blanket RLS on
-- those tables would turn hundreds of otherwise least-privilege runtime calls
-- into silent zero-row behavior without adding an authorization boundary (the
-- global runtime role is intentionally allowed to serve every tenant).
DO $$
DECLARE object RECORD;
BEGIN
    FOR object IN
        SELECT c.oid::regclass AS table_name,c.relname
          FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace
         WHERE n.nspname='public' AND c.relkind IN ('r','p')
           AND EXISTS (SELECT 1 FROM pg_attribute a
                        WHERE a.attrelid=c.oid AND a.attname='company_id'
                          AND a.attnum>0 AND NOT a.attisdropped)
           AND c.relname NOT LIKE 'company_vcs_%'
    LOOP
        EXECUTE format('DROP POLICY IF EXISTS company_isolation ON %s',object.table_name);
        IF object.relname IN (
            'company_bead_outbox_operations',
            'company_task_terminal_break_glass',
            'company_terminal_receipt_heads',
            'company_terminal_receipts',
            'company_control_action_offers',
            'company_control_commands'
        ) THEN
            EXECUTE format('ALTER TABLE %s ENABLE ROW LEVEL SECURITY',object.table_name);
            EXECUTE format('CREATE POLICY company_isolation ON %s USING (company_id=app_current_company_id()) WITH CHECK (company_id=app_current_company_id())',object.table_name);
        ELSE
            EXECUTE format('ALTER TABLE %s DISABLE ROW LEVEL SECURITY',object.table_name);
        END IF;
    END LOOP;
END $$;

DROP POLICY IF EXISTS company_isolation ON companies;
ALTER TABLE companies DISABLE ROW LEVEL SECURITY;

-- Indirect evidence tables inherit tenant identity through their immutable
-- parent.  These close the obvious RLS gap left by tables without company_id.
ALTER TABLE company_bead_outbox_events ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS company_isolation ON company_bead_outbox_events;
CREATE POLICY company_isolation ON company_bead_outbox_events USING (EXISTS (
    SELECT 1 FROM company_bead_outbox_operations operation
     WHERE operation.id=operation_id AND operation.company_id=app_current_company_id()
));
ALTER TABLE company_bead_outbox_attempts ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS company_isolation ON company_bead_outbox_attempts;
CREATE POLICY company_isolation ON company_bead_outbox_attempts USING (EXISTS (
    SELECT 1 FROM company_bead_outbox_operations operation
     WHERE operation.id=operation_id AND operation.company_id=app_current_company_id()
));
ALTER TABLE company_bead_outbox_attempt_results ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS company_isolation ON company_bead_outbox_attempt_results;
CREATE POLICY company_isolation ON company_bead_outbox_attempt_results USING (EXISTS (
    SELECT 1 FROM company_bead_outbox_attempts attempt
    JOIN company_bead_outbox_operations operation ON operation.id=attempt.operation_id
     WHERE attempt.id=attempt_id AND operation.company_id=app_current_company_id()
));

-- Fresh installs run all migrations as the Company OS migration owner, while
-- the pre-existing VCS migrations transfer only their routines. Normalize the
-- dedicated VCS relations back to their own owner before lane grants.
DO $$
DECLARE object RECORD;
BEGIN
    FOR object IN
        SELECT c.relkind,n.nspname,c.relname
          FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace
         WHERE n.nspname='public' AND c.relname LIKE 'company_vcs_%'
           AND c.relkind IN ('r','p','S')
           AND c.relowner=(SELECT oid FROM pg_roles WHERE rolname='hsm_company_migration_owner')
    LOOP
        IF object.relkind='S' THEN
            EXECUTE format('ALTER SEQUENCE %I.%I OWNER TO hsm_vcs_ledger_owner',object.nspname,object.relname);
        ELSE
            EXECUTE format('ALTER TABLE %I.%I OWNER TO hsm_vcs_ledger_owner',object.nspname,object.relname);
        END IF;
    END LOOP;
END $$;

-- Remove inherited/public access before granting literal lane allowlists.
REVOKE ALL ON ALL TABLES IN SCHEMA public FROM
    hsm_company_runtime,hsm_company_executor,hsm_company_reconciler,hsm_company_readonly;
REVOKE ALL ON ALL SEQUENCES IN SCHEMA public FROM
    hsm_company_runtime,hsm_company_executor,hsm_company_reconciler,hsm_company_readonly;
GRANT USAGE ON SCHEMA public TO
    hsm_company_runtime,hsm_company_executor,hsm_company_reconciler,hsm_company_readonly;

-- Restore the ordinary application surface explicitly after the blanket
-- revoke. These tables are not terminal authority ledgers; their existing
-- constraints/triggers remain authoritative. Dedicated VCS relations and the
-- protected evidence tables are deliberately excluded.
DO $$
DECLARE object RECORD;
BEGIN
    FOR object IN
        SELECT n.nspname,c.relname
          FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace
         WHERE n.nspname='public' AND c.relkind IN ('r','p')
           AND c.relname NOT LIKE 'company_vcs_%'
           AND c.relname NOT IN (
               'tasks','agent_runs','governance_events','bead_task_correlations',
               'company_bead_outbox_operations','company_bead_outbox_events',
               'company_bead_outbox_attempts','company_bead_outbox_attempt_results',
               'company_task_terminal_break_glass','company_terminal_receipt_heads',
               'company_terminal_receipts','company_control_action_offers',
               'company_control_commands','company_tenant_context_guard'
           )
    LOOP
        EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.%I TO hsm_company_runtime',
                       object.nspname,object.relname);
    END LOOP;
    FOR object IN
        SELECT n.nspname,c.relname
          FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace
         WHERE n.nspname='public' AND c.relkind='S'
           AND c.relname NOT LIKE 'company_vcs_%'
    LOOP
        EXECUTE format('GRANT USAGE,SELECT,UPDATE ON SEQUENCE %I.%I TO hsm_company_runtime',
                       object.nspname,object.relname);
    END LOOP;
END $$;

-- Minimal common read surface used by tenant-scoped live lanes.
GRANT SELECT ON companies,tasks,agent_runs,governance_events,
    bead_task_correlations,task_run_snapshots,agent_run_traces,run_feedback_events,
    company_bead_outbox_operations,company_bead_outbox_events,
    company_bead_outbox_attempts,company_bead_outbox_attempt_results,
    company_task_terminal_break_glass,company_terminal_receipt_heads,
    company_terminal_receipts,company_agents
TO hsm_company_runtime,hsm_company_executor,hsm_company_reconciler,hsm_company_readonly;
GRANT SELECT ON company_principal_tokens TO hsm_company_runtime;

-- Task terminal context remains trigger-owned, and linked terminal transitions
-- still require exact outbox/correlation evidence that runtime cannot mint.
GRANT SELECT,INSERT,UPDATE ON tasks TO hsm_company_runtime;
GRANT SELECT,INSERT,UPDATE ON agent_runs TO hsm_company_runtime;
GRANT SELECT,INSERT ON governance_events TO hsm_company_runtime;
REVOKE UPDATE,DELETE ON governance_events FROM hsm_company_runtime;
REVOKE DELETE ON agent_runs FROM hsm_company_runtime;
REVOKE INSERT,UPDATE,DELETE ON bead_task_correlations,company_bead_outbox_operations,
    company_bead_outbox_events,company_bead_outbox_attempts,
    company_bead_outbox_attempt_results,company_task_terminal_break_glass,
    company_terminal_receipt_heads,company_terminal_receipts
FROM hsm_company_runtime,hsm_company_executor,hsm_company_reconciler;

-- State transitions are constrained to nonterminal states.  This keeps normal
-- runtime task flow working without letting the runtime mint terminal proof.
CREATE OR REPLACE FUNCTION company_runtime_transition_task_state(
    p_company_id UUID,p_task_id UUID,p_expected_state TEXT,p_next_state TEXT
) RETURNS BOOLEAN LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE changed BIGINT;
BEGIN
    IF app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch';
    END IF;
    IF p_expected_state IN ('done','closed') OR p_next_state IN ('done','closed','close_pending')
       OR p_next_state NOT IN ('open','in_progress','blocked','waiting_admin','cancelled') THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='terminal or unsupported task transition requires governed settlement';
    END IF;
    UPDATE public.tasks SET state=p_next_state,updated_at=clock_timestamp()
     WHERE company_id=p_company_id AND id=p_task_id AND state=p_expected_state;
    GET DIAGNOSTICS changed=ROW_COUNT;
    RETURN changed=1;
END $$;

-- Runtime may create only nonterminal task rows. Every transition into or out
-- of a settled terminal row and every DELETE are fenced; supported completion
-- and deletion enter through the constrained definer routines below. No raw
-- runtime statement may create a valid-looking terminal_rewritten receipt.
CREATE OR REPLACE FUNCTION company_runtime_guard_task_authority()
RETURNS trigger LANGUAGE plpgsql
SET search_path = pg_catalog, public AS $$
BEGIN
    IF current_user='hsm_company_runtime' THEN
        IF TG_OP='INSERT' AND (
            NEW.state IN ('close_pending','done','closed')
            OR NEW.terminal_run_id IS NOT NULL OR NEW.terminal_generation<>0
        ) THEN
            RAISE EXCEPTION USING ERRCODE='42501',
                MESSAGE='runtime terminal task insert is forbidden';
        ELSIF TG_OP='DELETE' THEN
            RAISE EXCEPTION USING ERRCODE='42501',
                MESSAGE='runtime task delete requires constrained procedure';
        ELSIF TG_OP='UPDATE'
          AND (OLD.state IN ('done','closed') OR NEW.state IN ('done','closed')) THEN
            RAISE EXCEPTION USING ERRCODE='42501',
                MESSAGE='runtime terminal task rewrite requires constrained procedure';
        END IF;
    END IF;
    IF TG_OP='DELETE' THEN RETURN OLD; END IF;
    RETURN NEW;
END $$;

DROP TRIGGER IF EXISTS tasks_runtime_authority_guard ON tasks;
CREATE TRIGGER tasks_runtime_authority_guard
    BEFORE INSERT OR UPDATE OR DELETE ON tasks
    FOR EACH ROW EXECUTE FUNCTION company_runtime_guard_task_authority();

CREATE OR REPLACE FUNCTION company_runtime_apply_terminal_transition(
    p_company_id UUID,p_task_id UUID,p_expected_state TEXT,p_next_state TEXT
) RETURNS BOOLEAN LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE changed BIGINT;
BEGIN
    IF app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch';
    END IF;
    IF p_expected_state IN ('done','closed') OR p_next_state NOT IN ('done','closed') THEN
        RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='invalid terminal transition';
    END IF;
    UPDATE public.tasks SET state=p_next_state,updated_at=clock_timestamp()
     WHERE company_id=p_company_id AND id=p_task_id AND state=p_expected_state;
    GET DIAGNOSTICS changed=ROW_COUNT;
    RETURN changed=1;
END $$;

CREATE OR REPLACE FUNCTION company_runtime_delete_unsettled_task(
    p_company_id UUID,p_task_id UUID
) RETURNS BOOLEAN LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE task_state TEXT; changed BIGINT;
BEGIN
    IF app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch';
    END IF;
    SELECT task.state INTO task_state FROM public.tasks task
     WHERE task.company_id=p_company_id AND task.id=p_task_id FOR UPDATE;
    IF NOT FOUND THEN RETURN FALSE; END IF;
    IF task_state IN ('close_pending','done','closed')
       OR EXISTS (SELECT 1 FROM public.bead_task_correlations correlation
                   WHERE correlation.company_id=p_company_id AND correlation.task_id=p_task_id)
       OR EXISTS (SELECT 1 FROM public.company_bead_outbox_operations operation
                   WHERE operation.company_id=p_company_id AND operation.task_id=p_task_id)
       OR EXISTS (SELECT 1 FROM public.company_task_terminal_break_glass evidence
                   WHERE evidence.company_id=p_company_id AND evidence.task_id=p_task_id)
       OR EXISTS (SELECT 1 FROM public.company_terminal_receipts receipt
                   WHERE receipt.company_id=p_company_id AND receipt.task_id=p_task_id) THEN
        RAISE EXCEPTION USING ERRCODE='23514',
            MESSAGE='task with terminal authority evidence cannot be deleted';
    END IF;
    DELETE FROM public.tasks WHERE company_id=p_company_id AND id=p_task_id;
    GET DIAGNOSTICS changed=ROW_COUNT;
    RETURN changed=1;
END $$;

-- Correlations are terminal supporting evidence, so runtime never receives
-- raw INSERT. These procedures preserve the existing task-first lock order,
-- exact replay semantics, and authored receipt/correlation atomicity.
CREATE OR REPLACE FUNCTION company_runtime_link_bead_to_task(
    p_company_id UUID,p_bead_id TEXT,p_task_id UUID,
    p_provenance TEXT,p_actor TEXT
) RETURNS TABLE(correlation_id UUID,created BOOLEAN)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE task_state TEXT; existing RECORD; receipt_id UUID; v_correlation_id UUID;
        bead TEXT:=btrim(p_bead_id); provenance TEXT:=btrim(p_provenance);
        actor TEXT:=btrim(p_actor);
BEGIN
    IF app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch';
    END IF;
    IF bead!~'^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$'
       OR provenance='' OR char_length(provenance)>500
       OR actor='' OR char_length(actor)>200 THEN
        RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='invalid bead correlation request';
    END IF;
    SELECT task.state INTO task_state FROM public.tasks task
     WHERE task.company_id=p_company_id AND task.id=p_task_id FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE='P0002',MESSAGE='task_not_found';
    END IF;
    SELECT correlation.* INTO existing FROM public.bead_task_correlations correlation
     WHERE correlation.company_id=p_company_id AND correlation.bead_id=bead
       AND correlation.task_id=p_task_id AND correlation.phase='linked';
    IF FOUND THEN
        IF existing.provenance<>provenance OR existing.created_by<>actor THEN
            RAISE EXCEPTION USING ERRCODE='23514',MESSAGE='bead_link_idempotency_mismatch';
        END IF;
        RETURN QUERY SELECT existing.id,FALSE;
        RETURN;
    END IF;
    IF task_state<>'open' THEN
        RAISE EXCEPTION USING ERRCODE='23514',MESSAGE='bead_link_task_not_open';
    END IF;
    INSERT INTO public.governance_events(
        company_id,actor,action,subject_type,subject_id,payload,severity,origin
    ) VALUES (
        p_company_id,actor,'authored_bead_link','bead',bead,
        jsonb_build_object('schema','company_os.bead_link.v1','bead_id',bead,
          'task_id',p_task_id,'provenance',provenance),'info','system'
    ) RETURNING id INTO receipt_id;
    INSERT INTO public.bead_task_correlations(
        company_id,bead_id,task_id,receipt_id,phase,provenance,created_by
    ) VALUES (p_company_id,bead,p_task_id,receipt_id,'linked',provenance,actor)
    RETURNING id INTO v_correlation_id;
    RETURN QUERY SELECT v_correlation_id,TRUE;
END $$;

CREATE OR REPLACE FUNCTION company_runtime_stamp_bead_completion(
    p_company_id UUID,p_bead_id TEXT,p_run_id UUID,p_actor TEXT
) RETURNS TABLE(correlation_id UUID,created BOOLEAN)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE v_task_id UUID; run_row RECORD; existing RECORD; receipt_id UUID;
        v_correlation_id UUID; outcome TEXT; bead TEXT:=btrim(p_bead_id);
        actor TEXT:=btrim(p_actor);
BEGIN
    IF app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch';
    END IF;
    IF bead!~'^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$'
       OR actor='' OR char_length(actor)>200 THEN
        RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='invalid bead completion request';
    END IF;
    SELECT run.task_id INTO v_task_id FROM public.agent_runs run
     WHERE run.company_id=p_company_id AND run.id=p_run_id;
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE='P0002',MESSAGE='run not found in this company';
    END IF;
    IF v_task_id IS NULL THEN
        RAISE EXCEPTION USING ERRCODE='23514',
            MESSAGE='run has no task; completions must bind through a linked task';
    END IF;
    PERFORM 1 FROM public.tasks task
     WHERE task.company_id=p_company_id AND task.id=v_task_id FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE='P0002',MESSAGE='run task not found';
    END IF;
    SELECT run.task_id,run.status,run.finished_at INTO run_row
      FROM public.agent_runs run
     WHERE run.company_id=p_company_id AND run.id=p_run_id FOR UPDATE;
    IF NOT FOUND OR run_row.task_id IS DISTINCT FROM v_task_id THEN
        RAISE EXCEPTION USING ERRCODE='40001',MESSAGE='run task changed during completion stamping';
    END IF;
    outcome:=CASE
        WHEN run_row.status='settlement_pending' AND run_row.finished_at IS NULL THEN 'success'
        WHEN run_row.status IN ('success','error','cancelled') AND run_row.finished_at IS NOT NULL
            THEN run_row.status
        ELSE NULL END;
    IF outcome IS NULL THEN
        RAISE EXCEPTION USING ERRCODE='23514',MESSAGE='run has not finished';
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM public.bead_task_correlations correlation
         WHERE correlation.company_id=p_company_id AND correlation.bead_id=bead
           AND correlation.task_id=v_task_id AND correlation.phase='linked'
    ) THEN
        RAISE EXCEPTION USING ERRCODE='23514',MESSAGE='bead is not linked to run task';
    END IF;
    SELECT correlation.* INTO existing FROM public.bead_task_correlations correlation
     WHERE correlation.company_id=p_company_id AND correlation.bead_id=bead
       AND correlation.run_id=p_run_id AND correlation.phase='completed';
    IF FOUND THEN
        RETURN QUERY SELECT existing.id,FALSE;
        RETURN;
    END IF;
    INSERT INTO public.governance_events(
        company_id,actor,action,subject_type,subject_id,payload,severity,origin
    ) VALUES (
        p_company_id,actor,'authored_bead_completion','bead',bead,
        jsonb_build_object('schema','company_os.bead_completion.v1','bead_id',bead,
          'task_id',v_task_id,'run_id',p_run_id,'outcome',outcome),'info','system'
    ) RETURNING id INTO receipt_id;
    INSERT INTO public.bead_task_correlations(
        company_id,bead_id,task_id,run_id,receipt_id,phase,outcome,provenance,created_by
    ) VALUES (
        p_company_id,bead,v_task_id,p_run_id,receipt_id,'completed',outcome,
        'run_completion',actor
    ) RETURNING id INTO v_correlation_id;
    RETURN QUERY SELECT v_correlation_id,TRUE;
END $$;

CREATE OR REPLACE FUNCTION company_runtime_stamp_linked_successes(
    p_company_id UUID,p_task_id UUID,p_run_id UUID,p_actor TEXT
) RETURNS INTEGER
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE bead TEXT; did_create BOOLEAN; inserted INTEGER:=0;
BEGIN
    IF app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch';
    END IF;
    PERFORM 1 FROM public.tasks task
     WHERE task.company_id=p_company_id AND task.id=p_task_id FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE='P0002',MESSAGE='task_not_found';
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM public.agent_runs run
         WHERE run.company_id=p_company_id AND run.task_id=p_task_id
           AND run.id=p_run_id
           AND (
               (run.status='success' AND run.finished_at IS NOT NULL)
               OR (run.status='settlement_pending' AND run.finished_at IS NULL)
           )
    ) THEN
        RAISE EXCEPTION USING ERRCODE='23514',
            MESSAGE='linked completion requires an exact locally successful run';
    END IF;
    FOR bead IN
        SELECT correlation.bead_id FROM public.bead_task_correlations correlation
         WHERE correlation.company_id=p_company_id
           AND correlation.task_id=p_task_id AND correlation.phase='linked'
         ORDER BY correlation.bead_id
    LOOP
        SELECT result.created INTO did_create
          FROM company_runtime_stamp_bead_completion(
              p_company_id,bead,p_run_id,p_actor
          ) result;
        IF did_create THEN inserted:=inserted+1; END IF;
    END LOOP;
    RETURN inserted;
END $$;

-- Terminal publication may expose an already-persisted blocker to the
-- learning loop. Keep that idempotent side effect available to the Rust
-- classifier without granting any live lane raw INSERT on run_failure_events.
-- The function accepts only a classifier result for the exact published run
-- that already owns a blocker; it cannot create task/run/feedback evidence.
CREATE OR REPLACE FUNCTION company_record_published_feedback_failure(
    p_company_id UUID,p_run_id UUID,p_task_id UUID,p_company_agent_id UUID,
    p_failure_class TEXT,p_confidence REAL,p_evidence JSONB
) RETURNS UUID LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE existing_id UUID; inserted_id UUID; run_row RECORD;
BEGIN
    IF app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch';
    END IF;
    IF p_failure_class NOT IN (
        'schema_mismatch','policy_or_permission','format_error',
        'context_missing','tool_runtime','reasoning_error','instruction_gap'
    ) OR p_confidence NOT BETWEEN 0.0 AND 1.0
       OR jsonb_typeof(p_evidence) IS DISTINCT FROM 'object'
       OR octet_length(p_evidence::text)>16384 THEN
        RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='invalid feedback failure classification';
    END IF;
    SELECT run.task_id,run.company_agent_id,run.status INTO STRICT run_row
      FROM public.agent_runs run
     WHERE run.company_id=p_company_id AND run.id=p_run_id FOR SHARE;
    IF run_row.status='settlement_pending'
       OR run_row.task_id IS DISTINCT FROM p_task_id
       OR run_row.company_agent_id IS DISTINCT FROM p_company_agent_id
       OR NOT EXISTS (
           SELECT 1 FROM public.tasks task
            WHERE task.company_id=p_company_id AND task.id=p_task_id
              AND task.state IN ('done','closed') AND task.terminal_run_id=p_run_id
       )
       OR NOT EXISTS (
           SELECT 1 FROM public.run_feedback_events feedback
            WHERE feedback.company_id=p_company_id AND feedback.run_id=p_run_id
              AND feedback.kind='blocker'
       ) THEN
        RAISE EXCEPTION USING ERRCODE='23514',
            MESSAGE='feedback failure requires the exact published terminal run and blocker';
    END IF;
    SELECT failure.id INTO existing_id
      FROM public.run_failure_events failure
     WHERE failure.company_id=p_company_id AND failure.run_id=p_run_id
       AND failure.source='feedback_blocker'
     ORDER BY failure.created_at,failure.id LIMIT 1;
    IF FOUND THEN RETURN existing_id; END IF;
    INSERT INTO public.run_failure_events(
        company_id,run_id,task_id,company_agent_id,source,
        failure_class,confidence,evidence,classifier_version
    ) VALUES (
        p_company_id,p_run_id,p_task_id,p_company_agent_id,'feedback_blocker',
        p_failure_class,p_confidence,p_evidence,'v1'
    ) RETURNING id INTO inserted_id;
    RETURN inserted_id;
END $$;

-- Runtime can prepare exactly one external Beads intent, but it cannot write
-- governance/outbox evidence directly. The function derives the canonical
-- request hash, locks task -> idempotency key, validates the exact linked
-- task/run evidence, and commits receipt + operation + first event atomically.
CREATE OR REPLACE FUNCTION company_runtime_prepare_outbox(
    p_company_id UUID,p_bead_id TEXT,p_task_id UUID,p_run_id UUID,
    p_operation TEXT,p_idempotency_key TEXT,p_actor TEXT,
    p_governed_request_hash TEXT,p_not_after TIMESTAMPTZ
) RETURNS TABLE(operation_id UUID,created BOOLEAN)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE task_row RECORD; existing_operation RECORD; receipt_id UUID;
        v_operation_id UUID; computed_request_hash TEXT; receipt_payload JSONB;
        bounded_bead TEXT:=btrim(p_bead_id); bounded_actor TEXT:=btrim(p_actor);
        bounded_key TEXT:=btrim(p_idempotency_key);
BEGIN
    IF app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch';
    END IF;
    IF bounded_bead!~'^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$'
       OR bounded_actor='' OR char_length(bounded_actor)>200
       OR bounded_key='' OR char_length(bounded_key)>256
       OR p_operation NOT IN ('claim','close')
       OR (p_operation='claim' AND p_run_id IS NOT NULL)
       OR (p_operation='close' AND p_run_id IS NULL)
       OR (p_governed_request_hash IS NOT NULL
           AND p_governed_request_hash!~'^[0-9a-f]{64}$') THEN
        RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='invalid outbox preparation request';
    END IF;
    SELECT task.state,task.terminal_run_id,task.terminal_generation
      INTO STRICT task_row
      FROM public.tasks task
     WHERE task.company_id=p_company_id AND task.id=p_task_id FOR UPDATE;
    computed_request_hash:=encode(sha256(convert_to(
        'company_os.bead_outbox.request.v2'||chr(31)||bounded_bead||chr(31)||
        p_task_id::text||chr(31)||COALESCE(p_run_id::text,'')||chr(31)||
        p_operation||chr(31)||bounded_actor,'UTF8')),'hex');
    PERFORM pg_advisory_xact_lock(hashtext(p_company_id::text),
                                  hashtext('bead_outbox:'||bounded_key));
    SELECT operation.* INTO existing_operation
      FROM public.company_bead_outbox_operations operation
     WHERE operation.company_id=p_company_id
       AND operation.idempotency_key=bounded_key FOR UPDATE;
    IF FOUND THEN
        IF existing_operation.request_hash<>computed_request_hash THEN
            RAISE EXCEPTION USING ERRCODE='23514',
                MESSAGE='idempotency key is bound to a different Beads operation';
        END IF;
        RETURN QUERY SELECT existing_operation.id,FALSE;
        RETURN;
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM public.bead_task_correlations correlation
         WHERE correlation.company_id=p_company_id
           AND correlation.bead_id=bounded_bead
           AND correlation.task_id=p_task_id AND correlation.phase='linked'
    ) THEN
        RAISE EXCEPTION USING ERRCODE='23514',MESSAGE='bead is not linked to task';
    END IF;
    IF p_operation='claim' AND task_row.state<>'open' THEN
        RAISE EXCEPTION USING ERRCODE='23514',MESSAGE='claim task is not open';
    ELSIF p_operation='close' THEN
        IF task_row.state<>'close_pending'
           OR task_row.terminal_run_id IS DISTINCT FROM p_run_id
           OR NOT EXISTS (
               SELECT 1 FROM public.bead_task_correlations completion
                WHERE completion.company_id=p_company_id
                  AND completion.bead_id=bounded_bead
                  AND completion.task_id=p_task_id
                  AND completion.run_id=p_run_id
                  AND completion.phase='completed'
                  AND completion.outcome='success'
                  AND completion.receipt_id IS NOT NULL
           ) THEN
            RAISE EXCEPTION USING ERRCODE='23514',
                MESSAGE='close lacks exact successful correlated run evidence';
        END IF;
    END IF;
    IF p_not_after IS NOT NULL AND clock_timestamp()>=p_not_after THEN
        RETURN;
    END IF;
    receipt_payload:=jsonb_build_object(
        'schema','company_os.bead_outbox.v2','operation',p_operation,
        'task_id',p_task_id,'run_id',p_run_id,'idempotency_key',bounded_key,
        'task_terminal_generation',CASE WHEN p_operation='close'
            THEN to_jsonb(task_row.terminal_generation) ELSE NULL END,
        'claim_preparation_request_hash',p_governed_request_hash
    );
    INSERT INTO public.governance_events(
        company_id,actor,action,subject_type,subject_id,payload,severity,origin
    ) VALUES (p_company_id,bounded_actor,'authored_bead_outbox_prepared','bead',
        bounded_bead,receipt_payload,'info','system') RETURNING id INTO receipt_id;
    INSERT INTO public.company_bead_outbox_operations(
        company_id,bead_id,task_id,run_id,operation,idempotency_key,
        request_hash,receipt_id,created_by
    ) VALUES (p_company_id,bounded_bead,p_task_id,p_run_id,p_operation,bounded_key,
        computed_request_hash,receipt_id,bounded_actor) RETURNING id INTO v_operation_id;
    INSERT INTO public.company_bead_outbox_events(operation_id,sequence,kind,detail)
    VALUES (v_operation_id,0,'prepared',jsonb_build_object('receipt_id',receipt_id));
    RETURN QUERY SELECT v_operation_id,TRUE;
END $$;

CREATE OR REPLACE FUNCTION company_executor_settle_outbox(
    p_company_id UUID,p_operation_id UUID,p_classification TEXT,
    p_external_status TEXT,p_exit_code INTEGER,p_result_digest TEXT,
    p_gate_evidence_digest TEXT
) RETURNS TABLE(status TEXT,recorded BOOLEAN)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE operation RECORD; attempt RECORD; task_row RECORD; target_status TEXT;
        event_kind TEXT; observation_detail JSONB; computed_resolution_hash TEXT;
        operation_task_id UUID; lane TEXT; result_inserted BIGINT;
        linked_beads BIGINT; settlement_ready BOOLEAN;
BEGIN
    IF app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch';
    END IF;
    IF p_classification NOT IN ('applied','refused','ambiguous','command_failed',
        'gate_failed','stale_claim','revoked_claim','lost_success')
       OR p_result_digest IS NULL OR p_result_digest!~'^[0-9a-f]{64}$'
       OR (p_gate_evidence_digest IS NOT NULL AND p_gate_evidence_digest!~'^[0-9a-f]{64}$')
       OR (p_external_status IS NOT NULL AND p_external_status NOT IN
           ('open','in_progress','blocked','closed','missing','unknown')) THEN
        RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='invalid execution observation';
    END IF;
    observation_detail:=jsonb_build_object('schema','company_os.bead_outbox_observation.v2',
        'classification',p_classification,'external_status',p_external_status,
        'exit_code',p_exit_code,'result_digest',p_result_digest,
        'gate_evidence_digest',p_gate_evidence_digest);
    computed_resolution_hash:=encode(sha256(convert_to(observation_detail::text,'UTF8')),'hex');
    target_status := CASE p_classification
        WHEN 'applied' THEN 'applied' WHEN 'lost_success' THEN 'applied'
        WHEN 'ambiguous' THEN 'reconciliation_required' ELSE 'refused' END;

    -- A production LOGIN has exactly one capability membership. The explicit
    -- admin branch supports the separately authenticated migration/recovery
    -- lane and disposable superuser fixtures without weakening live lanes.
    IF pg_has_role(session_user,'hsm_company_executor','MEMBER')
       AND NOT pg_has_role(session_user,'hsm_company_reconciler','MEMBER') THEN
        lane:='executor';
    ELSIF pg_has_role(session_user,'hsm_company_reconciler','MEMBER')
       AND NOT pg_has_role(session_user,'hsm_company_executor','MEMBER') THEN
        lane:='reconciler';
    ELSIF pg_has_role(session_user,'hsm_company_migration_owner','MEMBER')
       OR EXISTS (SELECT 1 FROM pg_catalog.pg_roles
                   WHERE rolname=session_user AND rolsuper) THEN
        lane:='admin';
    ELSE
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='trusted settlement lane required';
    END IF;

    -- Preserve the canonical task -> outbox lock order used by admission,
    -- begin, settlement, feedback, and break-glass paths.
    SELECT candidate.task_id INTO operation_task_id
      FROM public.company_bead_outbox_operations candidate
     WHERE candidate.company_id=p_company_id AND candidate.id=p_operation_id;
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE='P0002',MESSAGE='operation not found';
    END IF;
    SELECT task.state,task.terminal_run_id,task.terminal_generation
      INTO task_row
      FROM public.tasks task
     WHERE task.company_id=p_company_id AND task.id=operation_task_id FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE='P0002',MESSAGE='operation task not found';
    END IF;
    SELECT * INTO STRICT operation FROM public.company_bead_outbox_operations candidate
     WHERE candidate.company_id=p_company_id AND candidate.id=p_operation_id FOR UPDATE;

    IF operation.status IN ('applied','refused') THEN
        IF operation.resolution_hash IS DISTINCT FROM computed_resolution_hash THEN
            RAISE EXCEPTION USING ERRCODE='23514',
                MESSAGE='operation is already terminal with different evidence';
        END IF;
        IF operation.operation='close' AND operation.status='applied'
           AND (task_row.state NOT IN ('close_pending','done','closed')
                OR task_row.terminal_run_id IS DISTINCT FROM operation.run_id
                OR NOT EXISTS (
                    SELECT 1 FROM public.governance_events receipt
                     WHERE receipt.company_id=p_company_id AND receipt.id=operation.receipt_id
                       AND receipt.payload->>'task_terminal_generation'
                           =task_row.terminal_generation::text
                )) THEN
            RAISE EXCEPTION USING ERRCODE='23514',
                MESSAGE='applied close replay is stale or terminal settlement is incomplete';
        END IF;
        RETURN QUERY SELECT operation.status::TEXT,FALSE;
        RETURN;
    END IF;
    IF operation.status='reconciliation_required'
       AND target_status='reconciliation_required' THEN
        IF operation.resolution_hash IS NOT DISTINCT FROM computed_resolution_hash THEN
            RETURN QUERY SELECT operation.status::TEXT,FALSE;
            RETURN;
        END IF;
        RAISE EXCEPTION USING ERRCODE='23514',
            MESSAGE='ambiguous operation requires a definitive reconciliation observation';
    END IF;
    IF lane='executor' AND operation.status<>'executing' THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='executor may settle only executing operations';
    ELSIF lane='reconciler' AND operation.status<>'reconciliation_required' THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='reconciler may settle only ambiguous operations';
    ELSIF lane='admin' AND operation.status NOT IN ('executing','reconciliation_required') THEN
        RAISE EXCEPTION USING ERRCODE='23514',MESSAGE='operation is not settleable';
    END IF;
    IF operation.status='reconciliation_required' AND target_status='reconciliation_required' THEN
        RAISE EXCEPTION USING ERRCODE='23514',MESSAGE='reconciliation must be definitive';
    END IF;
    IF target_status='applied' AND operation.operation='claim'
       AND p_external_status IS DISTINCT FROM 'in_progress' THEN
        RAISE EXCEPTION USING ERRCODE='23514',MESSAGE='applied claim requires in_progress observation';
    END IF;
    IF target_status='applied' AND operation.operation='close' THEN
        IF p_external_status IS DISTINCT FROM 'closed' THEN
            RAISE EXCEPTION USING ERRCODE='23514',
                MESSAGE='applied close requires observed external status closed';
        END IF;
        IF p_gate_evidence_digest IS NULL THEN
            RAISE EXCEPTION USING ERRCODE='23514',
                MESSAGE='close settlement requires governed gate evidence digest';
        END IF;
        IF NOT EXISTS (
            SELECT 1 FROM public.bead_task_correlations correlation
             WHERE correlation.company_id=p_company_id
               AND correlation.task_id=operation.task_id
               AND correlation.bead_id=operation.bead_id
               AND correlation.phase='linked'
        ) THEN
            RAISE EXCEPTION USING ERRCODE='23514',
                MESSAGE='close settlement refused: exact bead/task link is no longer available';
        END IF;
        IF operation.run_id IS NULL THEN
            RAISE EXCEPTION USING ERRCODE='23514',
                MESSAGE='applied close lacks exact immutable settlement evidence';
        END IF;
        IF task_row.state NOT IN ('close_pending','done','closed')
           OR task_row.terminal_run_id IS DISTINCT FROM operation.run_id THEN
            RAISE EXCEPTION USING ERRCODE='23514',
                MESSAGE='applied close settlement is stale for the current terminal run';
        END IF;
        IF NOT EXISTS (
               SELECT 1 FROM public.bead_task_correlations correlation
                WHERE correlation.company_id=p_company_id
                  AND correlation.task_id=operation.task_id
                  AND correlation.bead_id=operation.bead_id
                  AND correlation.run_id=operation.run_id
                  AND correlation.phase='completed' AND correlation.outcome='success'
                  AND correlation.receipt_id IS NOT NULL
           ) OR NOT EXISTS (
               SELECT 1 FROM public.governance_events receipt
                WHERE receipt.company_id=p_company_id AND receipt.id=operation.receipt_id
                  AND receipt.payload->>'task_terminal_generation'
                      =task_row.terminal_generation::text
           ) THEN
            RAISE EXCEPTION USING ERRCODE='23514',MESSAGE='applied close lacks exact immutable settlement evidence';
        END IF;
    END IF;
    SELECT * INTO STRICT attempt FROM public.company_bead_outbox_attempts
     WHERE operation_id=p_operation_id ORDER BY attempt_number DESC LIMIT 1;
    INSERT INTO public.company_bead_outbox_attempt_results(
        attempt_id,resolution_hash,classification,external_status,exit_code,
        result_digest,gate_evidence_digest,detail
    ) VALUES (attempt.id,computed_resolution_hash,p_classification,p_external_status,
        p_exit_code,p_result_digest,p_gate_evidence_digest,observation_detail)
    ON CONFLICT(attempt_id,resolution_hash) DO NOTHING;
    GET DIAGNOSTICS result_inserted=ROW_COUNT;
    IF result_inserted<>1 THEN
        RAISE EXCEPTION USING ERRCODE='23514',MESSAGE='execution result replay did not match operation state';
    END IF;
    UPDATE public.company_bead_outbox_operations
       SET status=target_status,external_observation=observation_detail,
           resolution_hash=computed_resolution_hash,updated_at=clock_timestamp()
     WHERE id=p_operation_id;
    event_kind:=CASE WHEN operation.status='reconciliation_required'
        THEN 'reconciled_'||target_status ELSE target_status END;
    INSERT INTO public.company_bead_outbox_events(operation_id,sequence,kind,detail)
    SELECT p_operation_id,COALESCE(max(sequence)+1,0),event_kind,
           jsonb_build_object('attempt_id',attempt.id,'observation',observation_detail)
      FROM public.company_bead_outbox_events WHERE operation_id=p_operation_id;
    IF target_status='applied' AND operation.operation='close' THEN
        SELECT NOT EXISTS (
            SELECT 1
              FROM public.company_task_terminal_settlement_evidence(
                  p_company_id,operation.task_id,operation.run_id
              ) evidence
             WHERE evidence.violation IS NOT NULL
        ) INTO settlement_ready;
    END IF;
    IF target_status='applied' AND operation.operation='close'
       AND task_row.state='close_pending' AND settlement_ready THEN
        UPDATE public.tasks SET state='done',updated_at=clock_timestamp()
         WHERE company_id=p_company_id AND id=operation.task_id
           AND state='close_pending' AND terminal_run_id=operation.run_id;
        IF NOT FOUND THEN
            RAISE EXCEPTION USING ERRCODE='40001',MESSAGE='close settlement task changed concurrently';
        END IF;
        SELECT count(*) INTO linked_beads
          FROM public.company_task_terminal_settlement_evidence(
              p_company_id,operation.task_id,operation.run_id
          );
        INSERT INTO public.governance_events(
            company_id,actor,action,subject_type,subject_id,payload,severity,origin
        ) VALUES (
            p_company_id,operation.created_by,'task_completed_after_external_close',
            'task',operation.task_id::text,jsonb_build_object(
                'schema','company_os.task_terminal_settlement.v1',
                'task_id',operation.task_id,'run_id',operation.run_id,
                'expected_run_id',operation.run_id,'close_operation_id',operation.id,
                'linked_beads',linked_beads,'from_state','close_pending','to_state','done'
            ),'info','system'
        );
    ELSIF target_status='applied' AND operation.operation='close'
       AND task_row.state IN ('done','closed') THEN
        IF NOT EXISTS (
            SELECT 1 FROM public.company_task_terminal_break_glass evidence
             WHERE evidence.company_id=p_company_id
               AND evidence.task_id=operation.task_id
               AND evidence.expected_run_id=operation.run_id
               AND evidence.terminal_generation=task_row.terminal_generation
        ) THEN
            RAISE EXCEPTION USING ERRCODE='23514',
                MESSAGE='terminal close settlement requires current break-glass evidence';
        END IF;
        INSERT INTO public.governance_events(
            company_id,actor,action,subject_type,subject_id,payload,severity,origin
        ) VALUES (
            p_company_id,operation.created_by,'linked_terminal_break_glass_reconciled',
            'task',operation.task_id::text,jsonb_build_object(
                'schema','company_os.linked_terminal_break_glass_reconciliation.v1',
                'task_id',operation.task_id,'run_id',operation.run_id,
                'close_operation_id',operation.id,'bead_id',operation.bead_id,
                'outcome','definitive_external_close_applied'
            ),'info','system'
        );
    END IF;
    RETURN QUERY SELECT target_status,TRUE;
END $$;

-- The executor can only move an existing prepared operation into execution;
-- it cannot create the operation, run, correlation, governance receipt, or
-- terminal task evidence on which settlement depends.
CREATE OR REPLACE FUNCTION company_executor_begin_outbox(
    p_company_id UUID,p_operation_id UUID,p_execution_key TEXT,
    p_executor_identity TEXT,p_executor_version TEXT
) RETURNS TABLE(attempt_id UUID,created BOOLEAN)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE operation RECORD; task_id UUID; v_attempt_id UUID; existing_attempt RECORD;
BEGIN
    IF app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch';
    END IF;
    IF btrim(p_execution_key)='' OR char_length(p_execution_key)>256
       OR btrim(p_executor_identity)='' OR char_length(p_executor_identity)>128
       OR btrim(p_executor_version)='' OR char_length(p_executor_version)>64 THEN
        RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='invalid execution identity';
    END IF;
    -- Preserve the application-wide task -> outbox lock order. Read the
    -- parent identity without locking, lock the task, then re-read the exact
    -- operation FOR UPDATE so a concurrent transition cannot cross the gap.
    SELECT candidate.task_id INTO STRICT task_id
      FROM public.company_bead_outbox_operations candidate
     WHERE candidate.company_id=p_company_id AND candidate.id=p_operation_id;
    PERFORM 1 FROM public.tasks task
     WHERE task.company_id=p_company_id AND task.id=task_id FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE='23503',MESSAGE='operation task not found';
    END IF;
    SELECT * INTO STRICT operation FROM public.company_bead_outbox_operations candidate
     WHERE candidate.company_id=p_company_id AND candidate.id=p_operation_id FOR UPDATE;
    IF operation.status<>'prepared' THEN
        SELECT attempt.* INTO existing_attempt
          FROM public.company_bead_outbox_attempts attempt
         WHERE attempt.operation_id=p_operation_id
           AND attempt.execution_key=p_execution_key;
        IF NOT FOUND THEN
            RAISE EXCEPTION USING ERRCODE='23514',
                MESSAGE='operation already has a different execution key and requires reconciliation';
        END IF;
        IF existing_attempt.executor_identity<>p_executor_identity
           OR existing_attempt.executor_version<>p_executor_version THEN
            RAISE EXCEPTION USING ERRCODE='23514',
                MESSAGE='execution key is bound to another executor identity';
        END IF;
        IF operation.operation='close' AND NOT EXISTS (
            SELECT 1 FROM public.tasks task
            JOIN public.governance_events receipt
              ON receipt.company_id=task.company_id AND receipt.id=operation.receipt_id
            WHERE task.company_id=p_company_id AND task.id=operation.task_id
              AND task.state IN ('close_pending','done','closed')
              AND task.terminal_run_id=operation.run_id
              AND receipt.payload->>'task_terminal_generation'=task.terminal_generation::text
        ) THEN
            RAISE EXCEPTION USING ERRCODE='23514',
                MESSAGE='close execution replay is stale for the task terminal generation';
        END IF;
        RETURN QUERY SELECT existing_attempt.id,FALSE;
        RETURN;
    END IF;
    IF operation.operation='close' AND NOT EXISTS (
        SELECT 1 FROM public.tasks task
        JOIN public.governance_events receipt
          ON receipt.company_id=task.company_id AND receipt.id=operation.receipt_id
        WHERE task.company_id=p_company_id AND task.id=operation.task_id
          AND task.state='close_pending' AND task.terminal_run_id=operation.run_id
          AND receipt.payload->>'task_terminal_generation'=task.terminal_generation::text
    ) THEN
        RAISE EXCEPTION USING ERRCODE='23514',
            MESSAGE='close execution is stale for the task terminal generation';
    END IF;
    INSERT INTO public.company_bead_outbox_attempts(
        operation_id,attempt_number,execution_key,executor_identity,
        executor_version,expected_before,expected_after
    ) VALUES (
        p_operation_id,1,p_execution_key,p_executor_identity,p_executor_version,
        CASE operation.operation WHEN 'claim' THEN 'open' ELSE 'in_progress' END,
        CASE operation.operation WHEN 'claim' THEN 'in_progress' ELSE 'closed' END
    ) RETURNING id INTO v_attempt_id;
    UPDATE public.company_bead_outbox_operations SET status='executing',updated_at=clock_timestamp()
     WHERE id=p_operation_id;
    INSERT INTO public.company_bead_outbox_events(operation_id,sequence,kind,detail)
    SELECT p_operation_id,COALESCE(max(sequence)+1,0),'executing',jsonb_build_object(
        'attempt_id',v_attempt_id,'executor_identity',p_executor_identity,
        'executor_version',p_executor_version)
      FROM public.company_bead_outbox_events WHERE operation_id=p_operation_id;
    RETURN QUERY SELECT v_attempt_id,TRUE;
END $$;

-- Reconciler break-glass is one indivisible, token-revalidated operation.  No
-- caller receives raw INSERT/UPDATE on governance, evidence, or tasks.
CREATE OR REPLACE FUNCTION company_reconciler_break_glass(
    p_company_id UUID,p_task_id UUID,p_to_state TEXT,p_expected_run_id UUID,
    p_actor TEXT,p_principal_token_hash TEXT,p_reason TEXT,p_idempotency_key TEXT
) RETURNS TABLE(evidence_id UUID,created BOOLEAN)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE task_row RECORD; existing RECORD; receipt_id UUID; v_evidence_id UUID;
        v_principal_token_id UUID;
        computed_request_hash TEXT; residual JSONB;
BEGIN
    IF app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch';
    END IF;
    IF NOT (
        (pg_has_role(session_user,'hsm_company_reconciler','MEMBER')
         AND NOT pg_has_role(session_user,'hsm_company_executor','MEMBER')
         AND NOT pg_has_role(session_user,'hsm_company_runtime','MEMBER'))
        OR pg_has_role(session_user,'hsm_company_migration_owner','MEMBER')
        OR EXISTS (SELECT 1 FROM pg_catalog.pg_roles
                    WHERE rolname=session_user AND rolsuper)
    ) THEN
        RAISE EXCEPTION USING ERRCODE='42501',
            MESSAGE='reconciler or migration-admin capability required';
    END IF;
    IF p_to_state NOT IN ('done','closed')
       OR btrim(p_actor)='' OR char_length(p_actor)>200
       OR p_principal_token_hash!~'^[0-9a-f]{64}$'
       OR btrim(p_reason)='' OR char_length(p_reason)>500
       OR btrim(p_idempotency_key)='' OR char_length(p_idempotency_key)>256 THEN
        RAISE EXCEPTION USING ERRCODE='P0001',MESSAGE='break_glass_invalid_request';
    END IF;

    -- Preserve the system-wide task -> evidence lock order. The route already
    -- authenticated before entering this privileged lane; this transaction
    -- still revalidates the exact token after it owns the task lock.
    SELECT task.state,task.terminal_run_id,task.terminal_generation
      INTO task_row
      FROM public.tasks task
     WHERE task.company_id=p_company_id AND task.id=p_task_id FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE='P0001',MESSAGE='task_not_found';
    END IF;
    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::text),
        hashtext('terminal_break_glass:'||btrim(p_idempotency_key))
    );
    SELECT token.id INTO v_principal_token_id
      FROM public.company_principal_tokens token
        JOIN public.company_agents agent ON agent.company_id=token.company_id
          AND agent.id=token.principal_id
        WHERE token.company_id=p_company_id AND token.token_hash=p_principal_token_hash
          AND token.principal=btrim(p_actor) AND token.principal_kind='company_agent'
          AND token.status='active' AND (token.expires_at IS NULL OR token.expires_at>now())
          AND agent.name=btrim(p_actor) AND agent.status='active'
          AND lower(agent.role) IN ('owner','admin');
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE='P0001',MESSAGE='break_glass_owner_admin_required';
    END IF;

    computed_request_hash:=encode(sha256(convert_to(jsonb_build_object(
        'schema','company_os.linked_terminal_break_glass.v1','company_id',p_company_id,
        'task_id',p_task_id,'to_state',p_to_state,'expected_run_id',p_expected_run_id,
        'terminal_generation',task_row.terminal_generation,'actor',btrim(p_actor),
        'reason',btrim(p_reason))::text,'UTF8')),'hex');
    SELECT evidence.* INTO existing
      FROM public.company_task_terminal_break_glass evidence
     WHERE evidence.company_id=p_company_id
       AND evidence.idempotency_key=btrim(p_idempotency_key);
    IF FOUND THEN
        IF existing.request_hash<>computed_request_hash
           OR existing.task_id<>p_task_id OR existing.to_state<>p_to_state
           OR existing.expected_run_id IS DISTINCT FROM p_expected_run_id
           OR existing.actor<>btrim(p_actor) OR existing.reason<>btrim(p_reason) THEN
            RAISE EXCEPTION USING ERRCODE='P0001',MESSAGE='break_glass_idempotency_mismatch';
        END IF;
        IF task_row.state<>existing.to_state
           OR task_row.terminal_generation<>existing.terminal_generation
           OR task_row.terminal_run_id IS DISTINCT FROM existing.expected_run_id
           OR NOT EXISTS (
               SELECT 1 FROM public.governance_events receipt
                WHERE receipt.company_id=p_company_id AND receipt.id=existing.receipt_id
                  AND receipt.action='authored_linked_terminal_break_glass'
                  AND receipt.origin='system' AND receipt.actor=existing.actor
                  AND receipt.subject_type='task' AND receipt.subject_id=p_task_id::text
                  AND receipt.payload->>'request_hash'=existing.request_hash
           ) THEN
            RAISE EXCEPTION USING ERRCODE='P0001',MESSAGE='break_glass_stale_replay';
        END IF;
        RETURN QUERY SELECT existing.id,FALSE;
        RETURN;
    END IF;

    IF task_row.state IN ('done','closed') THEN
        RAISE EXCEPTION USING ERRCODE='P0001',MESSAGE='task_already_terminal';
    ELSIF task_row.state<>'close_pending' THEN
        RAISE EXCEPTION USING ERRCODE='P0001',MESSAGE='break_glass_close_pending_required';
    ELSIF task_row.terminal_run_id IS DISTINCT FROM p_expected_run_id THEN
        RAISE EXCEPTION USING ERRCODE='P0001',MESSAGE='break_glass_wrong_terminal_run';
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM public.bead_task_correlations correlation
         WHERE correlation.company_id=p_company_id
           AND correlation.task_id=p_task_id AND correlation.phase='linked'
    ) THEN
        RAISE EXCEPTION USING ERRCODE='P0001',MESSAGE='break_glass_unlinked_task';
    END IF;
    SELECT jsonb_agg(jsonb_build_object(
        'bead_id',CASE
            WHEN evidence.bead_id!~'^[A-Za-z0-9][A-Za-z0-9.-]{0,127}$'
              OR evidence.bead_id~*'(hsmp_|sk_(live|test|prod)_|bearer[[:space:]])'
            THEN '[redacted]' ELSE evidence.bead_id END,
        'violation',evidence.violation,
        'close_operation_id',evidence.close_operation_id,
        'close_run_id',evidence.close_run_id,'ledger_sequence',evidence.ledger_sequence
    ) ORDER BY evidence.bead_id) INTO residual
      FROM public.company_task_terminal_settlement_evidence(
          p_company_id,p_task_id,p_expected_run_id
      ) evidence WHERE evidence.violation IS NOT NULL;
    IF residual IS NULL THEN
        RAISE EXCEPTION USING ERRCODE='P0001',MESSAGE='break_glass_settlement_already_satisfied';
    ELSIF jsonb_array_length(residual)>128 THEN
        RAISE EXCEPTION USING ERRCODE='P0001',MESSAGE='break_glass_link_bound_exceeded';
    END IF;
    INSERT INTO public.governance_events(
        company_id,actor,action,subject_type,subject_id,payload,severity,origin
    ) VALUES (p_company_id,btrim(p_actor),'authored_linked_terminal_break_glass',
        'task',p_task_id::text,jsonb_build_object(
          'schema','company_os.linked_terminal_break_glass.v1',
          'task_id',p_task_id,'from_state',task_row.state,'to_state',p_to_state,
          'expected_run_id',p_expected_run_id,'terminal_generation',task_row.terminal_generation,
          'reason',btrim(p_reason),'request_hash',computed_request_hash,
          'residual_inconsistency',residual,'auth_mode','principal_token',
          'principal_token_id',v_principal_token_id,
          'authenticated_principal',btrim(p_actor)),'warn','system')
    RETURNING id INTO receipt_id;
    INSERT INTO public.company_task_terminal_break_glass(
        company_id,task_id,from_state,to_state,expected_run_id,terminal_generation,
        reason,actor,idempotency_key,request_hash,residual_inconsistency,receipt_id
    ) VALUES (p_company_id,p_task_id,task_row.state,p_to_state,p_expected_run_id,
        task_row.terminal_generation,btrim(p_reason),btrim(p_actor),btrim(p_idempotency_key),
        computed_request_hash,residual,receipt_id) RETURNING id INTO v_evidence_id;
    UPDATE public.tasks SET state=p_to_state,updated_at=clock_timestamp()
     WHERE company_id=p_company_id AND id=p_task_id AND state='close_pending';
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE='40001',MESSAGE='break_glass_stale_replay';
    END IF;
    RETURN QUERY SELECT v_evidence_id,TRUE;
END $$;

REVOKE ALL ON FUNCTION company_terminal_receipt_hash(UUID,UUID,BIGINT,UUID,UUID,BIGINT,TEXT,TEXT,TEXT,JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_append_terminal_receipt() FROM PUBLIC;
REVOKE ALL ON FUNCTION company_verify_terminal_receipt_chain(UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION app_current_company_id() FROM PUBLIC;
REVOKE ALL ON FUNCTION company_set_tenant_context(UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_authenticate_principal_token(UUID,TEXT,BOOLEAN) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_resolve_task_company_for_token(UUID,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_runtime_transition_task_state(UUID,UUID,TEXT,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_runtime_apply_terminal_transition(UUID,UUID,TEXT,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_runtime_delete_unsettled_task(UUID,UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_runtime_link_bead_to_task(UUID,TEXT,UUID,TEXT,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_runtime_stamp_bead_completion(UUID,TEXT,UUID,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_runtime_stamp_linked_successes(UUID,UUID,UUID,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_record_published_feedback_failure(UUID,UUID,UUID,UUID,TEXT,REAL,JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_runtime_prepare_outbox(UUID,TEXT,UUID,UUID,TEXT,TEXT,TEXT,TEXT,TIMESTAMPTZ) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_executor_begin_outbox(UUID,UUID,TEXT,TEXT,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_executor_settle_outbox(UUID,UUID,TEXT,TEXT,INTEGER,TEXT,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_reconciler_break_glass(UUID,UUID,TEXT,UUID,TEXT,TEXT,TEXT,TEXT) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION company_set_tenant_context(UUID) TO
    hsm_company_runtime,hsm_company_executor,hsm_company_reconciler,hsm_company_readonly;
GRANT EXECUTE ON FUNCTION app_current_company_id() TO
    hsm_company_runtime,hsm_company_executor,hsm_company_reconciler,hsm_company_readonly;
GRANT EXECUTE ON FUNCTION company_authenticate_principal_token(UUID,TEXT,BOOLEAN)
    TO hsm_company_runtime,hsm_company_readonly;
GRANT EXECUTE ON FUNCTION company_resolve_task_company_for_token(UUID,TEXT)
    TO hsm_company_runtime;
GRANT EXECUTE ON FUNCTION company_verify_terminal_receipt_chain(UUID) TO
    hsm_company_runtime,hsm_company_executor,hsm_company_reconciler,hsm_company_readonly;
GRANT EXECUTE ON FUNCTION company_runtime_transition_task_state(UUID,UUID,TEXT,TEXT)
    TO hsm_company_runtime;
GRANT EXECUTE ON FUNCTION company_runtime_apply_terminal_transition(UUID,UUID,TEXT,TEXT)
    TO hsm_company_runtime;
GRANT EXECUTE ON FUNCTION company_runtime_delete_unsettled_task(UUID,UUID)
    TO hsm_company_runtime;
GRANT EXECUTE ON FUNCTION company_runtime_link_bead_to_task(UUID,TEXT,UUID,TEXT,TEXT)
    TO hsm_company_runtime;
GRANT EXECUTE ON FUNCTION company_runtime_stamp_bead_completion(UUID,TEXT,UUID,TEXT)
    TO hsm_company_runtime;
GRANT EXECUTE ON FUNCTION company_runtime_stamp_linked_successes(UUID,UUID,UUID,TEXT)
    TO hsm_company_runtime;
GRANT EXECUTE ON FUNCTION company_record_published_feedback_failure(UUID,UUID,UUID,UUID,TEXT,REAL,JSONB)
    TO hsm_company_runtime,hsm_company_executor,hsm_company_reconciler;
GRANT EXECUTE ON FUNCTION company_runtime_prepare_outbox(UUID,TEXT,UUID,UUID,TEXT,TEXT,TEXT,TEXT,TIMESTAMPTZ)
    TO hsm_company_runtime;
GRANT EXECUTE ON FUNCTION company_executor_begin_outbox(UUID,UUID,TEXT,TEXT,TEXT)
    TO hsm_company_executor;
GRANT EXECUTE ON FUNCTION company_executor_settle_outbox(UUID,UUID,TEXT,TEXT,INTEGER,TEXT,TEXT)
    TO hsm_company_executor,hsm_company_reconciler;
GRANT EXECUTE ON FUNCTION company_reconciler_break_glass(UUID,UUID,TEXT,UUID,TEXT,TEXT,TEXT,TEXT)
    TO hsm_company_reconciler;

-- New migrations run as this owner (enforced by the Rust connection setup).
-- Defaults are read-only; every future write grant must be literal in the
-- migration that owns its protocol.
ALTER DEFAULT PRIVILEGES FOR ROLE hsm_company_migration_owner IN SCHEMA public
    REVOKE ALL ON TABLES FROM PUBLIC;
ALTER DEFAULT PRIVILEGES FOR ROLE hsm_company_migration_owner IN SCHEMA public
    GRANT SELECT ON TABLES TO hsm_company_readonly;
ALTER DEFAULT PRIVILEGES FOR ROLE hsm_company_migration_owner IN SCHEMA public
    REVOKE ALL ON FUNCTIONS FROM PUBLIC;
