-- Durable deletion evidence that survives the tenant cascade.
--
-- governance_events is intentionally tenant-scoped and therefore disappears
-- when its company is deleted.  This small ledger has no FK to companies: it
-- is the non-tenant audit boundary for the one mutation whose subject is being
-- physically erased.  The application inserts the same id into this table and
-- governance_events in one authenticated transaction; the latter is useful
-- while the tenant still exists, while this row remains after the cascade.

CREATE TABLE public.company_deletion_receipts (
    id          UUID PRIMARY KEY,
    company_id  UUID NOT NULL,
    actor       TEXT NOT NULL,
    action      TEXT NOT NULL DEFAULT 'company_deleted',
    subject_id  UUID NOT NULL,
    payload     JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_deletion_receipts_action_chk
        CHECK (action = 'company_deleted'),
    CONSTRAINT company_deletion_receipts_actor_chk
        CHECK (btrim(actor) <> '' AND char_length(actor) <= 200),
    CONSTRAINT company_deletion_receipts_payload_chk
        CHECK (jsonb_typeof(payload) = 'object')
);

CREATE INDEX company_deletion_receipts_company_idx
    ON public.company_deletion_receipts(company_id, created_at DESC);

-- The ledger is append-only for the runtime capability roles.  The migration
-- owner retains the ability to repair schema state without granting runtime
-- callers UPDATE or DELETE authority.
REVOKE ALL ON public.company_deletion_receipts FROM PUBLIC;
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT ON public.company_deletion_receipts TO hsm_company_runtime;
        REVOKE UPDATE, DELETE ON public.company_deletion_receipts FROM hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_deletion_receipts TO hsm_company_readonly;
        REVOKE INSERT, UPDATE, DELETE ON public.company_deletion_receipts FROM hsm_company_readonly;
    END IF;
END
$$;
