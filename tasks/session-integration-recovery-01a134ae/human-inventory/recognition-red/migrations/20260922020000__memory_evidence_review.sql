-- Generated/imported claims are retained candidates; only settled-artifact
-- replay plus an authenticated review can publish an evidence-backed revision.
ALTER TABLE company_memory_admission_receipts
    DROP CONSTRAINT company_memory_admission_receipts_targets_chk;
ALTER TABLE company_memory_admission_receipts
    ADD CONSTRAINT company_memory_admission_receipts_targets_chk CHECK (
        array_position(target_memory_ids, NULL) IS NULL
        AND array_position(evaluated_candidate_ids, NULL) IS NULL
        AND (
            (decision IN ('merge','supersede','contradict','quarantine') AND cardinality(target_memory_ids)>0)
            OR (decision IN ('admit','reject') AND cardinality(target_memory_ids)=0)
            OR (decision='quarantine' AND reason_code='evidence_review_required')
        )
    );
ALTER TABLE company_memory_quarantine
    ADD COLUMN writer_principal_id UUID,
    DROP CONSTRAINT company_memory_quarantine_conflicts_chk;
ALTER TABLE company_memory_quarantine
    ADD CONSTRAINT company_memory_quarantine_conflicts_chk CHECK (
        array_position(conflicting_memory_ids, NULL) IS NULL
        AND (cardinality(conflicting_memory_ids)>0 OR reason_code='evidence_review_required')
    );

-- Historical links intentionally survive ordinary deletion of the projection.
-- Legacy/manual notes have no row here and are explicitly asserted, not verified.
CREATE TABLE memory_revs (
    revision_id UUID PRIMARY KEY,
    company_id UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    memory_id UUID NOT NULL,
    candidate_id UUID NOT NULL,
    subject_key TEXT NOT NULL,
    content_digest TEXT NOT NULL CHECK (content_digest ~ '^sha256:[0-9a-f]{64}$'),
    parent_revision_digest TEXT NOT NULL CHECK (parent_revision_digest ~ '^sha256:[0-9a-f]{64}$'),
    evidence_ids UUID[] NOT NULL CHECK (cardinality(evidence_ids)>0 AND array_position(evidence_ids,NULL) IS NULL),
    verification JSONB NOT NULL,
    content JSONB NOT NULL,
    reviewer_principal_id UUID NOT NULL,
    commit_event_id UUID NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE(company_id,memory_id),
    UNIQUE(company_id,candidate_id),
    UNIQUE(company_id,subject_key,parent_revision_digest)
);
CREATE INDEX memory_revs_subject_head ON memory_revs(company_id,subject_key,created_at DESC);

CREATE FUNCTION memory_revs_forbid_mutation() RETURNS trigger
LANGUAGE plpgsql SET search_path=pg_catalog,public AS $$
BEGIN
    IF TG_OP='DELETE' AND NOT EXISTS(SELECT 1 FROM companies WHERE id=OLD.company_id) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'memory_revs is append-only; append a revision or archive event';
END $$;
CREATE TRIGGER memory_revs_immutable BEFORE UPDATE OR DELETE ON memory_revs
    FOR EACH ROW EXECUTE FUNCTION memory_revs_forbid_mutation();

CREATE FUNCTION memory_quarantine_writer_identity_immutable() RETURNS trigger
LANGUAGE plpgsql SET search_path=pg_catalog,public AS $$
BEGIN
    IF NEW.writer_principal_id IS DISTINCT FROM OLD.writer_principal_id THEN
        RAISE EXCEPTION 'candidate writer principal is immutable';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER memory_quarantine_writer_identity_immutable BEFORE UPDATE ON company_memory_quarantine
    FOR EACH ROW EXECUTE FUNCTION memory_quarantine_writer_identity_immutable();
GRANT SELECT,INSERT ON memory_revs TO hsm_company_runtime;
ALTER TABLE memory_revs ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON memory_revs
    USING(company_id=public.app_current_company_id())
    WITH CHECK(company_id=public.app_current_company_id());
REVOKE ALL ON memory_revs FROM PUBLIC;

-- A caller cannot retain a verified label while replacing the proven claim.
-- Derived embedding refresh and current-version flags remain disposable.
-- The predecessor FK may become NULL after projection deletion; memory_revs
-- retains the immutable parent digest. New columns are frozen by default.
CREATE FUNCTION memory_verified_content_immutable() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public AS $$
BEGIN
    IF EXISTS(SELECT 1 FROM memory_revs WHERE company_id=OLD.company_id AND memory_id=OLD.id)
       AND (to_jsonb(NEW) - ARRAY['embedding_json','embedding_vec','updated_at','is_latest','supersedes_memory_id'])
           IS DISTINCT FROM
           (to_jsonb(OLD) - ARRAY['embedding_json','embedding_vec','updated_at','is_latest','supersedes_memory_id']) THEN
        RAISE EXCEPTION 'verified memory content is immutable; append and review a successor revision';
    END IF;
    RETURN NEW;
END $$;
REVOKE ALL ON FUNCTION memory_verified_content_immutable() FROM PUBLIC;
CREATE TRIGGER memory_verified_content_immutable BEFORE UPDATE ON company_memory_entries_stored
    FOR EACH ROW EXECUTE FUNCTION memory_verified_content_immutable();

CREATE INDEX task_events_plan_evidence_lookup ON task_events
    (company_id,(payload->>'evidenceId')) WHERE event_type='executable_plan_step_evidence';
