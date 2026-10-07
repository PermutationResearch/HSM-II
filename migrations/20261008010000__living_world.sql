-- Living world: the behaviour a company adds to Company OS by prompting.
--
-- A model (or a person) proposes a definition version; the kernel checks it
-- (crates/company-os-world); a person decides; the accepted version becomes the
-- name's head and anyone authorised can call it with no model involved. Calls
-- read and write a small per-company key/value state. Every step is recorded
-- in an append-only event ledger, and rollback moves a head back to an
-- earlier accepted version.

CREATE TABLE IF NOT EXISTS public.company_world_versions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    name TEXT NOT NULL CHECK (name ~ '^[a-z][a-z0-9-]*[?!]?$' AND length(name) <= 64),
    version INTEGER NOT NULL CHECK (version > 0),
    source TEXT NOT NULL CHECK (length(source) BETWEEN 1 AND 65536),
    source_sha256 TEXT NOT NULL CHECK (source_sha256 ~ '^[0-9a-f]{64}$'),
    examples JSONB NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(examples) = 'array'),
    doc TEXT NOT NULL DEFAULT '',
    params JSONB NOT NULL DEFAULT '[]'::jsonb,
    effect TEXT NOT NULL CHECK (effect IN ('pure', 'reads_state', 'writes_state')),
    check_report JSONB NOT NULL,
    checks_passed BOOLEAN NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('pending_review', 'failed_checks', 'accepted', 'rejected')),
    -- The request in a person's words that led to this proposal.
    intent TEXT NOT NULL DEFAULT '' CHECK (length(intent) <= 4000),
    repairs_version_id UUID NULL,
    repair_of_error JSONB NULL,
    proposed_by TEXT NOT NULL,
    proposed_by_kind TEXT NOT NULL CHECK (proposed_by_kind IN ('agent', 'human')),
    proposed_by_principal_id UUID NULL,
    proposed_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    decided_by TEXT NULL,
    decided_at TIMESTAMPTZ NULL,
    decision_note TEXT NULL CHECK (decision_note IS NULL OR length(decision_note) <= 4000),
    UNIQUE (company_id, id),
    UNIQUE (company_id, name, version),
    FOREIGN KEY (company_id, repairs_version_id)
        REFERENCES public.company_world_versions(company_id, id),
    CHECK ((status IN ('accepted', 'rejected')) = (decided_by IS NOT NULL AND decided_at IS NOT NULL)),
    CHECK (status <> 'accepted' OR checks_passed)
);

CREATE INDEX IF NOT EXISTS company_world_versions_status_idx
    ON public.company_world_versions (company_id, status, proposed_at DESC);
CREATE INDEX IF NOT EXISTS company_world_versions_name_idx
    ON public.company_world_versions (company_id, name, version DESC);

CREATE TABLE IF NOT EXISTS public.company_world_heads (
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    version_id UUID NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('active', 'retired')),
    updated_by TEXT NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, name),
    FOREIGN KEY (company_id, version_id) REFERENCES public.company_world_versions(company_id, id)
);

CREATE TABLE IF NOT EXISTS public.company_world_state (
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    key TEXT NOT NULL CHECK (key ~ '^[A-Za-z0-9_.:/-]{1,200}$'),
    value JSONB NOT NULL,
    revision BIGINT NOT NULL DEFAULT 1 CHECK (revision > 0),
    updated_by TEXT NOT NULL,
    updated_by_event_id UUID NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, key)
);

CREATE TABLE IF NOT EXISTS public.company_world_events (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN (
        'requested', 'proposed', 'accepted', 'rejected', 'rolled_back', 'retired', 'called', 'call_failed')),
    name TEXT NOT NULL,
    version_id UUID NULL,
    actor TEXT NOT NULL,
    actor_kind TEXT NOT NULL CHECK (actor_kind IN ('agent', 'human')),
    payload JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE (company_id, id),
    FOREIGN KEY (company_id, version_id) REFERENCES public.company_world_versions(company_id, id)
);

CREATE INDEX IF NOT EXISTS company_world_events_recent_idx
    ON public.company_world_events (company_id, created_at DESC);
CREATE INDEX IF NOT EXISTS company_world_events_name_idx
    ON public.company_world_events (company_id, name, created_at DESC);

CREATE OR REPLACE FUNCTION public.company_world_events_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE'
       AND (pg_trigger_depth() > 1
            OR NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id)) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'company_world_events are append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

DROP TRIGGER IF EXISTS company_world_events_append_only ON public.company_world_events;
CREATE TRIGGER company_world_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_world_events
    FOR EACH ROW EXECUTE FUNCTION public.company_world_events_forbid_mutation();

-- A version's source, examples and provenance never change after it is
-- proposed; only its decision columns do, once, and the check report may be
-- refreshed while it is still pending.
CREATE OR REPLACE FUNCTION public.company_world_versions_guard()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        IF pg_trigger_depth() > 1
           OR NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
            RETURN OLD;
        END IF;
        RAISE EXCEPTION 'company_world_versions are never deleted'
            USING ERRCODE = 'check_violation';
    END IF;
    IF NEW.id IS DISTINCT FROM OLD.id
       OR NEW.company_id IS DISTINCT FROM OLD.company_id
       OR NEW.name IS DISTINCT FROM OLD.name
       OR NEW.version IS DISTINCT FROM OLD.version
       OR NEW.source IS DISTINCT FROM OLD.source
       OR NEW.source_sha256 IS DISTINCT FROM OLD.source_sha256
       OR NEW.examples IS DISTINCT FROM OLD.examples
       OR NEW.intent IS DISTINCT FROM OLD.intent
       OR NEW.repairs_version_id IS DISTINCT FROM OLD.repairs_version_id
       OR NEW.repair_of_error IS DISTINCT FROM OLD.repair_of_error
       OR NEW.proposed_by IS DISTINCT FROM OLD.proposed_by
       OR NEW.proposed_by_kind IS DISTINCT FROM OLD.proposed_by_kind
       OR NEW.proposed_by_principal_id IS DISTINCT FROM OLD.proposed_by_principal_id
       OR NEW.proposed_at IS DISTINCT FROM OLD.proposed_at THEN
        RAISE EXCEPTION 'a world definition version is immutable once proposed'
            USING ERRCODE = 'check_violation';
    END IF;
    IF OLD.status IN ('accepted', 'rejected') THEN
        RAISE EXCEPTION 'a decided world definition version cannot change'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

DROP TRIGGER IF EXISTS company_world_versions_guard ON public.company_world_versions;
CREATE TRIGGER company_world_versions_guard
    BEFORE UPDATE OR DELETE ON public.company_world_versions
    FOR EACH ROW EXECUTE FUNCTION public.company_world_versions_guard();

-- Decisions, rollbacks and retirements are made by people.
DROP TRIGGER IF EXISTS company_human_only_decider ON public.company_world_versions;
CREATE TRIGGER company_human_only_decider
    BEFORE INSERT OR UPDATE ON public.company_world_versions
    FOR EACH ROW EXECUTE FUNCTION public.company_forbid_model_driven_decider('decided_by');

DROP TRIGGER IF EXISTS company_human_only_decider ON public.company_world_heads;
CREATE TRIGGER company_human_only_decider
    BEFORE INSERT OR UPDATE ON public.company_world_heads
    FOR EACH ROW EXECUTE FUNCTION public.company_forbid_model_driven_decider('updated_by');

ALTER TABLE public.company_world_versions ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_world_versions FORCE ROW LEVEL SECURITY;
ALTER TABLE public.company_world_heads ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_world_heads FORCE ROW LEVEL SECURITY;
ALTER TABLE public.company_world_state ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_world_state FORCE ROW LEVEL SECURITY;
ALTER TABLE public.company_world_events ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_world_events FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS company_world_versions_tenant_isolation ON public.company_world_versions;
CREATE POLICY company_world_versions_tenant_isolation ON public.company_world_versions
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());
DROP POLICY IF EXISTS company_world_heads_tenant_isolation ON public.company_world_heads;
CREATE POLICY company_world_heads_tenant_isolation ON public.company_world_heads
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());
DROP POLICY IF EXISTS company_world_state_tenant_isolation ON public.company_world_state;
CREATE POLICY company_world_state_tenant_isolation ON public.company_world_state
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());
DROP POLICY IF EXISTS company_world_events_tenant_isolation ON public.company_world_events;
CREATE POLICY company_world_events_tenant_isolation ON public.company_world_events
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());

REVOKE ALL ON public.company_world_versions FROM PUBLIC;
REVOKE ALL ON public.company_world_heads FROM PUBLIC;
REVOKE ALL ON public.company_world_state FROM PUBLIC;
REVOKE ALL ON public.company_world_events FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT, UPDATE ON public.company_world_versions TO hsm_company_runtime;
        GRANT SELECT, INSERT, UPDATE ON public.company_world_heads TO hsm_company_runtime;
        GRANT SELECT, INSERT, UPDATE, DELETE ON public.company_world_state TO hsm_company_runtime;
        GRANT SELECT, INSERT ON public.company_world_events TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_world_versions, public.company_world_heads,
            public.company_world_state, public.company_world_events TO hsm_company_readonly;
    END IF;
END
$$;
