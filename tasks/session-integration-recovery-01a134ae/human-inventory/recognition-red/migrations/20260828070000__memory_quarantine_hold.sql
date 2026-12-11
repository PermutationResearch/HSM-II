-- Holding store for memory writes that admission quarantined for human review.
--
-- Quarantine previously denied the write outright: the row was never inserted
-- and the admission receipt is deliberately body-free, so the rejected claim
-- was destroyed and no reviewer could ever see what had been rejected. This
-- table retains the exact sanitized payload the canonical sink would have
-- persisted, bound to the receipt that explains the decision.
--
-- It is a SEPARATE table rather than a flag on company_memory_entries on
-- purpose: retrieval's `latest_only` filter defaults to false, so an unreviewed
-- claim living in the memories table would be visible to ordinary search
-- unless every current and future query remembered to exclude it. Nothing
-- retrieves from this table, so a quarantined claim cannot leak by omission.

CREATE TABLE company_memory_quarantine (
    id                      UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id              UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    -- Ties the held payload to the append-only receipt explaining the decision.
    candidate_id            UUID NOT NULL,
    reason_code             TEXT NOT NULL,
    -- Memories this claim was found to conflict with, as decided by admission.
    conflicting_memory_ids  UUID[] NOT NULL DEFAULT '{}',

    -- Sanitized payload: exactly what insert_memory would have written.
    scope                   TEXT NOT NULL,
    company_agent_id        UUID,
    project_id              UUID,
    title                   TEXT NOT NULL,
    body                    TEXT NOT NULL DEFAULT '',
    tags                    TEXT[] NOT NULL DEFAULT ARRAY[]::TEXT[],
    source                  TEXT NOT NULL,
    kind                    TEXT,
    context_key             TEXT,
    artifact_type           TEXT,
    summary_l0              TEXT,
    summary_l1              TEXT,
    source_type             TEXT,
    source_uri              TEXT,
    entity_type             TEXT,
    entity_id               TEXT,
    written_by              TEXT,
    writer_model            TEXT,
    policy_version          TEXT,
    run_id                  UUID,

    -- Review lifecycle. Resolution actions are not implemented yet; these
    -- columns exist so a reviewer's decision has a defined place to land
    -- rather than being bolted on later.
    review_state            TEXT NOT NULL DEFAULT 'pending',
    reviewed_at             TIMESTAMPTZ,
    reviewed_by             TEXT,
    review_note             TEXT,
    created_at              TIMESTAMPTZ NOT NULL DEFAULT now(),

    CONSTRAINT company_memory_quarantine_candidate_key
        UNIQUE (company_id, candidate_id),
    CONSTRAINT company_memory_quarantine_review_state_chk CHECK (
        review_state IN ('pending', 'released', 'discarded')
    ),
    -- A resolved row must say who resolved it and when; a pending row must not.
    CONSTRAINT company_memory_quarantine_review_pair_chk CHECK (
        (review_state = 'pending'
            AND reviewed_at IS NULL AND reviewed_by IS NULL)
        OR (review_state <> 'pending'
            AND reviewed_at IS NOT NULL AND reviewed_by IS NOT NULL)
    ),
    CONSTRAINT company_memory_quarantine_conflicts_chk CHECK (
        array_position(conflicting_memory_ids, NULL) IS NULL
        AND cardinality(conflicting_memory_ids) > 0
    ),
    CONSTRAINT company_memory_quarantine_text_bounds_chk CHECK (
        char_length(reason_code) BETWEEN 1 AND 512
        AND char_length(scope) BETWEEN 1 AND 64
        AND char_length(title) BETWEEN 1 AND 4096
        AND char_length(source) BETWEEN 1 AND 256
        AND (reviewed_by IS NULL OR char_length(reviewed_by) BETWEEN 1 AND 256)
        AND (review_note IS NULL OR char_length(review_note) BETWEEN 1 AND 4096)
    )
);

CREATE INDEX idx_company_memory_quarantine_pending
    ON company_memory_quarantine(company_id, created_at DESC, id)
    WHERE review_state = 'pending';

CREATE INDEX idx_company_memory_quarantine_entity
    ON company_memory_quarantine(company_id, entity_type, entity_id);

COMMENT ON TABLE company_memory_quarantine IS
    'Tenant-bound holding store for memory writes quarantined by admission. Payload columns are immutable after insert; only the review lifecycle may change. Nothing retrieves memories from this table.';

-- The held claim is evidence of what a writer tried to assert. Allowing it to
-- be edited before review would let the reviewed text differ from the
-- submitted text, so only the review lifecycle columns may ever change.
CREATE OR REPLACE FUNCTION public.company_memory_quarantine_freeze_payload()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        -- Company erasure remains supported; ordinary deletion does not.
        IF NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
            RETURN OLD;
        END IF;
        RAISE EXCEPTION 'company_memory_quarantine rows are retained for review; DELETE is forbidden'
            USING ERRCODE = 'check_violation';
    END IF;

    IF NEW.id IS DISTINCT FROM OLD.id
        OR NEW.company_id IS DISTINCT FROM OLD.company_id
        OR NEW.candidate_id IS DISTINCT FROM OLD.candidate_id
        OR NEW.reason_code IS DISTINCT FROM OLD.reason_code
        OR NEW.conflicting_memory_ids IS DISTINCT FROM OLD.conflicting_memory_ids
        OR NEW.scope IS DISTINCT FROM OLD.scope
        OR NEW.company_agent_id IS DISTINCT FROM OLD.company_agent_id
        OR NEW.project_id IS DISTINCT FROM OLD.project_id
        OR NEW.title IS DISTINCT FROM OLD.title
        OR NEW.body IS DISTINCT FROM OLD.body
        OR NEW.tags IS DISTINCT FROM OLD.tags
        OR NEW.source IS DISTINCT FROM OLD.source
        OR NEW.kind IS DISTINCT FROM OLD.kind
        OR NEW.context_key IS DISTINCT FROM OLD.context_key
        OR NEW.artifact_type IS DISTINCT FROM OLD.artifact_type
        OR NEW.summary_l0 IS DISTINCT FROM OLD.summary_l0
        OR NEW.summary_l1 IS DISTINCT FROM OLD.summary_l1
        OR NEW.source_type IS DISTINCT FROM OLD.source_type
        OR NEW.source_uri IS DISTINCT FROM OLD.source_uri
        OR NEW.entity_type IS DISTINCT FROM OLD.entity_type
        OR NEW.entity_id IS DISTINCT FROM OLD.entity_id
        OR NEW.written_by IS DISTINCT FROM OLD.written_by
        OR NEW.writer_model IS DISTINCT FROM OLD.writer_model
        OR NEW.policy_version IS DISTINCT FROM OLD.policy_version
        OR NEW.run_id IS DISTINCT FROM OLD.run_id
        OR NEW.created_at IS DISTINCT FROM OLD.created_at
    THEN
        RAISE EXCEPTION 'company_memory_quarantine payload is immutable; only the review lifecycle may change'
            USING ERRCODE = 'check_violation';
    END IF;

    -- A resolved review is final: reopening would let one claim be adjudicated
    -- twice with no record of the first outcome.
    IF OLD.review_state <> 'pending' AND NEW.review_state IS DISTINCT FROM OLD.review_state THEN
        RAISE EXCEPTION 'company_memory_quarantine review outcome is final once recorded'
            USING ERRCODE = 'check_violation';
    END IF;

    RETURN NEW;
END
$$;

REVOKE ALL ON FUNCTION public.company_memory_quarantine_freeze_payload() FROM PUBLIC;

CREATE TRIGGER company_memory_quarantine_freeze_payload_trg
    BEFORE UPDATE OR DELETE ON company_memory_quarantine
    FOR EACH ROW EXECUTE FUNCTION public.company_memory_quarantine_freeze_payload();

GRANT SELECT, INSERT, UPDATE ON company_memory_quarantine TO hsm_company_runtime;

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_trigger
         WHERE tgrelid = 'public.company_memory_quarantine'::regclass
           AND tgname = 'company_memory_quarantine_freeze_payload_trg'
           AND NOT tgisinternal
           AND tgenabled = 'O'
           AND tgtype = 27
    ) THEN
        RAISE EXCEPTION 'memory quarantine payload-freeze trigger is missing or incompatible';
    END IF;
END
$$;
