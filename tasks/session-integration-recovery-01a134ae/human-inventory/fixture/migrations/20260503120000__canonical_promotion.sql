-- Canonical promotion: Postgres shared memory → versioned docs in git.
--
-- Adds two columns to company_memory_entries so the API can track which rows
-- have been promoted to canonical docs and where they live on disk.
--
-- canonical_at         — stamped when promote-to-canonical succeeds; NULL means
--                        the entry has not been reviewed and committed to git.
-- canonical_doc_path   — repo-relative path of the written doc (e.g.
--                        "docs/company-os/decisions/2026-05-03-my-decision.md").
--
-- Also adds canonical_doc_path to self_improvement_skills so the Compound
-- phase can record where it wrote the doc when a proposal is applied.

ALTER TABLE company_memory_entries
    ADD COLUMN IF NOT EXISTS canonical_at       TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS canonical_doc_path TEXT;

CREATE INDEX IF NOT EXISTS idx_company_memory_canonical
    ON company_memory_entries(company_id, canonical_at)
    WHERE canonical_at IS NOT NULL;

ALTER TABLE self_improvement_skills
    ADD COLUMN IF NOT EXISTS canonical_doc_path TEXT;
