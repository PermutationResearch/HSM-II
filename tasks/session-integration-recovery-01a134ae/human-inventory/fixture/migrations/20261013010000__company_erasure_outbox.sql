-- Erasure outbox for bytes a deleted company leaves outside Postgres (review R2).
--
-- `DELETE FROM companies` cascades every tenant row, including the
-- company_blob_artifacts pointers that name the company's object-store keys.
-- The deletion transaction therefore records one outbox row per object and per
-- server-managed directory before the cascade. Like company_deletion_receipts,
-- this table has no FK to companies so it survives the cascade; erasure runs
-- only after the deletion commits and is retried until it succeeds.
--
-- A row never carries a filesystem path. It names a managed root kind that the
-- server resolves from its own configuration, plus one directory entry name,
-- so a forged row cannot point erasure outside the managed roots.
--
-- No row-level security, deliberately (like company_deletion_receipts): the
-- rows must outlive the company's own cascade and are drained after the
-- deletion commits, when no tenant context for the company can exist any more.
-- Rows carry no tenant content, only object keys and directory entry names.
--
-- Ported from fix/audit-tenant-security (20261006020000), renumbered after
-- main's migration head.

CREATE TABLE public.company_erasure_outbox (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL,
    deletion_receipt_id UUID NOT NULL
        REFERENCES public.company_deletion_receipts(id) ON DELETE RESTRICT,
    target_kind         TEXT NOT NULL,
    bucket              TEXT,
    object_key          TEXT,
    root_kind           TEXT,
    entry               TEXT,
    state               TEXT NOT NULL DEFAULT 'pending',
    attempts            INTEGER NOT NULL DEFAULT 0,
    last_error          TEXT,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    erased_at           TIMESTAMPTZ,
    CONSTRAINT company_erasure_outbox_kind_chk
        CHECK (target_kind IN ('object', 'managed_directory')),
    CONSTRAINT company_erasure_outbox_shape_chk CHECK (
        (target_kind = 'object'
            AND btrim(coalesce(bucket, '')) <> ''
            AND btrim(coalesce(object_key, '')) <> ''
            AND root_kind IS NULL AND entry IS NULL)
        OR
        (target_kind = 'managed_directory'
            AND root_kind IN ('appliance_workspaces', 'trace_exports')
            AND entry IS NOT NULL
            AND entry ~ '^[A-Za-z0-9_-]{1,160}$'
            AND bucket IS NULL AND object_key IS NULL)
    ),
    CONSTRAINT company_erasure_outbox_state_chk
        CHECK (state IN ('pending', 'erased')),
    CONSTRAINT company_erasure_outbox_erased_at_chk
        CHECK ((state = 'erased') = (erased_at IS NOT NULL)),
    CONSTRAINT company_erasure_outbox_attempts_chk
        CHECK (attempts >= 0),
    CONSTRAINT company_erasure_outbox_error_chk
        CHECK (last_error IS NULL OR char_length(last_error) <= 1000)
);

CREATE INDEX company_erasure_outbox_pending_idx
    ON public.company_erasure_outbox(created_at)
    WHERE state = 'pending';
CREATE INDEX company_erasure_outbox_company_idx
    ON public.company_erasure_outbox(company_id, created_at);

COMMENT ON TABLE public.company_erasure_outbox IS
    'Objects and managed directories a deleted company left outside Postgres; drained after the deletion commits.';

-- Rows are never deleted: an erased row is the evidence that erasure happened.
REVOKE ALL ON public.company_erasure_outbox FROM PUBLIC;
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT, UPDATE ON public.company_erasure_outbox TO hsm_company_runtime;
        REVOKE DELETE ON public.company_erasure_outbox FROM hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_erasure_outbox TO hsm_company_readonly;
    END IF;
END
$$;
