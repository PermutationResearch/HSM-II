-- Dataset content pinning for eval runs (bead hsm-eval-run-dataset-content-pinning-a5c).
--
-- Gap (found during the Dolt spike, docs/company-os/DOLT_DATA_BRANCHING_DESIGN_NOTE.md §5):
-- company_eval_runs.scorer_version pins the HARNESS git sha, but nothing pins
-- the CONTENT of the eval packs / recorded fixtures a run actually scored
-- against — packs are mutable in place, so a passing run could not prove which
-- bytes it scored. This migration adds the pin.
--
-- One canonical definition: the hash is a SQL function so every writer (the
-- eval scheduler via psql, the parity probe via sqlx) stamps the identical
-- value. Callers capture it at RUN START (the scheduler hashes when it exports
-- the pack, not when it records the result) so a mid-run pack edit shows up as
-- drift between the run's pin and the current hash — a ledger query:
--   SELECT id FROM company_eval_runs r
--   WHERE r.dataset_content_hash IS DISTINCT FROM
--         company_eval_dataset_content_hash(r.company_id);
--
-- Hash definition: sha256 over the jsonb array of enabled pack CONTENT rows
-- (label, persona, prompt, scorer, kpis, threshold, weight, recorded_fixtures)
-- ordered by label. Content only — ids and timestamps are identity/provenance,
-- not dataset bytes. jsonb key order is normalized by Postgres, so the text
-- rendering is deterministic for equal content. Empty/no packs hashes the
-- literal '[]' rather than NULL so "no dataset" is still a stable pin.

CREATE OR REPLACE FUNCTION company_eval_dataset_content_hash(p_company_id UUID)
RETURNS TEXT
LANGUAGE sql
STABLE
AS $$
    SELECT encode(sha256(convert_to(
        COALESCE(
            (SELECT jsonb_agg(
                        jsonb_build_object(
                            'label', p.label,
                            'persona', p.persona,
                            'prompt', p.prompt,
                            'scorer', p.scorer,
                            'kpis', p.kpis,
                            'threshold', p.threshold,
                            'weight', p.weight,
                            'recorded_fixtures', p.recorded_fixtures
                        )
                        ORDER BY p.label)
               FROM company_eval_packs p
              WHERE p.company_id = p_company_id
                AND p.enabled)::text,
            '[]'),
        'UTF8')), 'hex')
$$;

COMMENT ON FUNCTION company_eval_dataset_content_hash(UUID) IS
    'Canonical sha256 (hex) over the enabled eval-pack content for a company: jsonb array of (label, persona, prompt, scorer, kpis, threshold, weight, recorded_fixtures) ordered by label. The single definition every eval-run writer stamps; see 20260730000000__eval_run_dataset_content_hash.sql.';

ALTER TABLE company_eval_runs
    ADD COLUMN IF NOT EXISTS dataset_content_hash TEXT
        CHECK (dataset_content_hash IS NULL OR dataset_content_hash ~ '^[0-9a-f]{64}$');

COMMENT ON COLUMN company_eval_runs.dataset_content_hash IS
    'company_eval_dataset_content_hash(company_id) captured at run start. NULL only for legacy rows recorded before this pin existed. Insights derived under a different dataset hash are stale and must be re-derived (same governance invariant as scorer_version).';
