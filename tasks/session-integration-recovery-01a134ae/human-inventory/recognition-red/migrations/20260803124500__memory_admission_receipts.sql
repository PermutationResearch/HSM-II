-- Immutable, body-free evidence for every governed memory admission decision.
-- Candidate content and source locators are represented only by caller-supplied
-- hashes. There is deliberately no body, excerpt, source URI, or metadata JSON.

CREATE TABLE company_memory_admission_receipts (
    id                            UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id                    UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    candidate_id                  UUID NOT NULL,
    receipt_schema                TEXT NOT NULL DEFAULT 'hsm.memory-admission-receipt.v1',
    decision                      TEXT NOT NULL,
    reason_code                   TEXT NOT NULL,
    requires_human_review         BOOLEAN NOT NULL DEFAULT false,
    policy_version                TEXT NOT NULL,
    writer_policy_version         TEXT,
    source_type                   TEXT,
    writer_id                     TEXT,
    entity_type                   TEXT,
    entity_key_hash               TEXT,
    content_hash                  TEXT,
    source_hash                   TEXT,
    source_authority              SMALLINT,
    target_memory_ids             UUID[] NOT NULL DEFAULT '{}',
    evaluated_candidate_ids       UUID[] NOT NULL DEFAULT '{}',
    ignored_foreign_candidates    INTEGER NOT NULL DEFAULT 0,
    consolidation_method          TEXT,
    consolidation_parent_ids      UUID[] NOT NULL DEFAULT '{}',
    consolidation_parent_hashes   TEXT[] NOT NULL DEFAULT '{}',
    created_at                    TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_memory_admission_receipts_company_id_id_key
        UNIQUE (company_id, id),
    CONSTRAINT company_memory_admission_receipts_candidate_key
        UNIQUE (company_id, candidate_id),
    CONSTRAINT company_memory_admission_receipts_decision_chk CHECK (
        decision IN ('admit', 'quarantine', 'merge', 'supersede', 'contradict', 'reject')
    ),
    CONSTRAINT company_memory_admission_receipts_text_bounds_chk CHECK (
        char_length(receipt_schema) BETWEEN 1 AND 128
        AND char_length(reason_code) BETWEEN 1 AND 512
        AND char_length(policy_version) BETWEEN 1 AND 128
        AND (writer_policy_version IS NULL OR char_length(writer_policy_version) BETWEEN 1 AND 128)
        AND (source_type IS NULL OR char_length(source_type) BETWEEN 1 AND 128)
        AND (writer_id IS NULL OR char_length(writer_id) BETWEEN 1 AND 256)
        AND (entity_type IS NULL OR char_length(entity_type) BETWEEN 1 AND 128)
        AND (entity_key_hash IS NULL OR char_length(entity_key_hash) BETWEEN 1 AND 256)
        AND (content_hash IS NULL OR char_length(content_hash) BETWEEN 1 AND 256)
        AND (source_hash IS NULL OR char_length(source_hash) BETWEEN 1 AND 256)
        AND (consolidation_method IS NULL OR char_length(consolidation_method) BETWEEN 1 AND 128)
    ),
    CONSTRAINT company_memory_admission_receipts_entity_pair_chk CHECK (
        (entity_type IS NULL) = (entity_key_hash IS NULL)
    ),
    CONSTRAINT company_memory_admission_receipts_authority_chk CHECK (
        source_authority IS NULL OR source_authority BETWEEN 0 AND 100
    ),
    CONSTRAINT company_memory_admission_receipts_provenance_chk CHECK (
        decision = 'reject'
        OR (
            content_hash IS NOT NULL
            AND source_hash IS NOT NULL
            AND source_authority IS NOT NULL
            AND source_type IS NOT NULL
            AND writer_id IS NOT NULL
            AND writer_policy_version IS NOT NULL
        )
    ),
    CONSTRAINT company_memory_admission_receipts_review_chk CHECK (
        (decision = 'quarantine' AND requires_human_review)
        OR (decision <> 'quarantine' AND NOT requires_human_review)
    ),
    CONSTRAINT company_memory_admission_receipts_targets_chk CHECK (
        array_position(target_memory_ids, NULL) IS NULL
        AND array_position(evaluated_candidate_ids, NULL) IS NULL
        AND (
            (decision IN ('merge', 'supersede', 'contradict', 'quarantine') AND cardinality(target_memory_ids) > 0)
            OR (decision IN ('admit', 'reject') AND cardinality(target_memory_ids) = 0)
        )
    ),
    CONSTRAINT company_memory_admission_receipts_ignored_chk CHECK (
        ignored_foreign_candidates >= 0
    ),
    CONSTRAINT company_memory_admission_receipts_lineage_chk CHECK (
        array_position(consolidation_parent_ids, NULL) IS NULL
        AND array_position(consolidation_parent_hashes, NULL) IS NULL
        AND cardinality(consolidation_parent_ids) = cardinality(consolidation_parent_hashes)
        AND (
            (consolidation_method IS NULL AND cardinality(consolidation_parent_ids) = 0)
            OR (consolidation_method IS NOT NULL AND cardinality(consolidation_parent_ids) >= 2)
        )
    )
);

CREATE INDEX idx_company_memory_admission_receipts_company_created
    ON company_memory_admission_receipts(company_id, created_at DESC, id);

CREATE INDEX idx_company_memory_admission_receipts_human_review
    ON company_memory_admission_receipts(company_id, created_at, id)
    WHERE requires_human_review;

COMMENT ON TABLE company_memory_admission_receipts IS
    'Append-only, tenant-bound memory admission evidence containing hashes and stable references but never raw memory bodies.';
COMMENT ON COLUMN company_memory_admission_receipts.target_memory_ids IS
    'Historical memory UUID references intentionally retained after memory deletion; runtime admission must bind them to company_id before insert.';
COMMENT ON COLUMN company_memory_admission_receipts.consolidation_parent_hashes IS
    'Content digests paired positionally with consolidation_parent_ids; raw parent bodies are prohibited.';

CREATE OR REPLACE FUNCTION public.company_memory_admission_receipts_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    -- Company erasure remains supported while ordinary receipt mutation does not.
    IF TG_OP = 'DELETE' AND NOT EXISTS (
        SELECT 1 FROM public.companies WHERE id = OLD.company_id
    ) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'company_memory_admission_receipts is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

REVOKE ALL ON FUNCTION public.company_memory_admission_receipts_forbid_mutation() FROM PUBLIC;

CREATE TRIGGER company_memory_admission_receipts_append_only_trg
    BEFORE UPDATE OR DELETE ON company_memory_admission_receipts
    FOR EACH ROW EXECUTE FUNCTION public.company_memory_admission_receipts_forbid_mutation();

GRANT SELECT, INSERT ON company_memory_admission_receipts TO hsm_company_runtime;

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_trigger
         WHERE tgrelid = 'public.company_memory_admission_receipts'::regclass
           AND tgname = 'company_memory_admission_receipts_append_only_trg'
           AND NOT tgisinternal
           AND tgenabled = 'O'
           AND tgtype = 27
    ) THEN
        RAISE EXCEPTION 'memory admission receipt append-only trigger is missing or incompatible';
    END IF;
END
$$;
