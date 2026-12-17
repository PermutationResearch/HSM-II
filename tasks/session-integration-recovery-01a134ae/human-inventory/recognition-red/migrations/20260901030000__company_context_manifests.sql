-- Per-run context manifests: what the context compiler included, omitted,
-- truncated, and why.
--
-- The manifest existed (src/context_manifest.rs) but was only logged, sent to
-- telemetry, and returned inline in the llm-context response. Nothing durable
-- recorded what a run actually saw, so agent behaviour was not reproducible
-- from the ledger and the quality loop had nothing concrete to optimise. This
-- table is append-only: a manifest is a receipt of an assembly that happened.

CREATE TABLE company_context_manifests (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    task_id             UUID,
    run_id              UUID,
    scope               TEXT NOT NULL,
    schema              TEXT NOT NULL,
    total_raw_bytes     BIGINT NOT NULL,
    total_emitted_bytes BIGINT NOT NULL,
    sections_included   INTEGER NOT NULL,
    sections_omitted    INTEGER NOT NULL,
    sections_truncated  INTEGER NOT NULL,
    rendered_digest     TEXT NOT NULL,
    manifest            JSONB NOT NULL,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_context_manifests_scope_chk
        CHECK (btrim(scope) <> '' AND char_length(scope) <= 64),
    CONSTRAINT company_context_manifests_schema_chk
        CHECK (btrim(schema) <> '' AND char_length(schema) <= 128),
    CONSTRAINT company_context_manifests_bytes_chk
        CHECK (total_raw_bytes >= 0 AND total_emitted_bytes >= 0),
    CONSTRAINT company_context_manifests_counts_chk
        CHECK (sections_included >= 0 AND sections_omitted >= 0 AND sections_truncated >= 0),
    CONSTRAINT company_context_manifests_digest_chk
        CHECK (rendered_digest LIKE 'sha256:%' AND char_length(rendered_digest) = 71),
    CONSTRAINT company_context_manifests_bounded_chk
        CHECK (octet_length(manifest::text) <= 262144)
);

CREATE INDEX company_context_manifests_task_idx
    ON company_context_manifests (company_id, task_id, created_at DESC);
CREATE INDEX company_context_manifests_run_idx
    ON company_context_manifests (company_id, run_id, created_at DESC)
    WHERE run_id IS NOT NULL;

CREATE OR REPLACE FUNCTION public.company_context_manifests_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    RAISE EXCEPTION 'company_context_manifests is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

REVOKE ALL ON FUNCTION public.company_context_manifests_forbid_mutation() FROM PUBLIC;
CREATE TRIGGER company_context_manifests_append_only
    BEFORE UPDATE OR DELETE ON public.company_context_manifests
    FOR EACH ROW EXECUTE FUNCTION public.company_context_manifests_forbid_mutation();

-- Runtime lanes append; nothing rewrites. Read lanes may inspect.
REVOKE ALL ON company_context_manifests FROM PUBLIC;
DO $do$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT ON company_context_manifests TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON company_context_manifests TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_reconciler') THEN
        GRANT SELECT ON company_context_manifests TO hsm_company_reconciler;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT ALL ON company_context_manifests TO hsm_admin;
    END IF;
END
$do$;
