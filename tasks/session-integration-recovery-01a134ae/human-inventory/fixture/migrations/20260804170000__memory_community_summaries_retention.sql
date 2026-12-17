-- Community summaries are a versioned cache, not an evidence ledger: every
-- member edit mints a new (graph_version, source_version) row and nothing
-- ever deleted superseded versions, so the append-only table grew without
-- bound on an ordinary read path. Allow deleting a row once a NEWER row
-- exists for the same (company_id, community_id); the current version and
-- UPDATE stay protected. The company-erasure escape hatch is preserved.

CREATE OR REPLACE FUNCTION public.memory_community_summaries_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' AND NOT EXISTS (
        SELECT 1 FROM public.companies WHERE id = OLD.company_id
    ) THEN
        RETURN OLD;
    END IF;
    IF TG_OP = 'DELETE' AND EXISTS (
        SELECT 1
          FROM public.memory_community_summaries newer
         WHERE newer.company_id = OLD.company_id
           AND newer.community_id = OLD.community_id
           AND (newer.created_at, newer.id) > (OLD.created_at, OLD.id)
    ) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'memory_community_summaries allows deleting superseded versions only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

GRANT DELETE ON memory_community_summaries TO hsm_company_runtime;

CREATE INDEX IF NOT EXISTS idx_memory_community_summaries_retention
    ON memory_community_summaries(company_id, community_id, created_at DESC, id DESC);

-- The unused search GIN index is pure write amplification on every version
-- insert; community ranking reads summary_text in Rust, never via tsquery.
DROP INDEX IF EXISTS idx_memory_community_summaries_search;

-- Join the RLS scaffolding coverage set (same treatment as the tables in
-- 20260520150000: policy present, NO FORCE until the GUC flip migration).
DO $$
DECLARE
    tbl TEXT;
    tables TEXT[] := ARRAY[
        'memory_community_summaries',
        'company_memory_admission_receipts'
    ];
BEGIN
    FOREACH tbl IN ARRAY tables LOOP
        IF EXISTS (SELECT 1 FROM information_schema.tables
                   WHERE table_schema = 'public' AND table_name = tbl) THEN
            EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', tbl);
            EXECUTE format(
                'DROP POLICY IF EXISTS company_isolation ON %I',
                tbl
            );
            EXECUTE format(
                'CREATE POLICY company_isolation ON %I
                 USING (company_id = app_current_company_id())
                 WITH CHECK (company_id = app_current_company_id())',
                tbl
            );
            EXECUTE format('ALTER TABLE %I NO FORCE ROW LEVEL SECURITY', tbl);
        END IF;
    END LOOP;
END
$$;
