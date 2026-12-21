-- Verification is inert; activation/review identities and manual rollback remain attributable.
ALTER TABLE trace_skill_promotions
    ADD COLUMN verifier_identity_id UUID REFERENCES human_identities(id),
    ADD COLUMN reviewer_identity_id UUID REFERENCES human_identities(id),
    ADD COLUMN activator_identity_id UUID REFERENCES human_identities(id),
    ADD COLUMN rollback_identity_id UUID REFERENCES human_identities(id),
    ADD COLUMN reviewed_at TIMESTAMPTZ,
    ADD COLUMN activated_by TEXT,
    ADD COLUMN activation_notes TEXT,
    ADD COLUMN activated_skill_content_sha256 TEXT,
    ADD COLUMN activated_at TIMESTAMPTZ,
    ADD COLUMN activation_generation BIGINT NOT NULL DEFAULT 0 CHECK (activation_generation >= 0),
    ADD COLUMN rollout_observations JSONB NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(rollout_observations)='array'),
    ADD COLUMN activation_evidence JSONB NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(activation_evidence)='object'),
    ADD COLUMN rolled_back_at TIMESTAMPTZ,
    ADD COLUMN rollback_reason TEXT,
    ADD CONSTRAINT trace_skill_release_identity_separation CHECK (
        (reviewer_identity_id IS NULL OR verifier_identity_id IS NULL OR reviewer_identity_id <> verifier_identity_id)
        AND (activator_identity_id IS NULL OR verifier_identity_id IS NULL OR activator_identity_id <> verifier_identity_id)
        AND (activator_identity_id IS NULL OR reviewer_identity_id IS NULL OR activator_identity_id <> reviewer_identity_id)
    );
ALTER TABLE trace_skill_promotions DROP CONSTRAINT trace_skill_promotions_status_chk;
ALTER TABLE trace_skill_promotions ADD CONSTRAINT trace_skill_promotions_status_chk
    CHECK (status IN ('proposed','verified','promoted','rejected','rolled_back'));
COMMENT ON COLUMN trace_skill_promotions.rollout_observations IS
    'Server-observed matching trace outcomes; flags do not automatically revert live behavior.';

CREATE FUNCTION trace_skill_verified_candidate_immutable() RETURNS trigger
LANGUAGE plpgsql SET search_path=pg_catalog,public AS $$
BEGIN
    IF OLD.status <> 'proposed' AND
       (NEW.company_id,NEW.trace_id,NEW.proposed_skill_slug,NEW.proposed_name,
        NEW.proposed_description,NEW.proposed_body,NEW.skill_content_digest,
        NEW.proposed_memory_title,NEW.proposed_memory_body,NEW.proposed_memory_tags,
        NEW.proposed_by,NEW.verifier_identity_id,NEW.regression_eval_run_id,
        NEW.evidence_trace_ids,NEW.evidence_task_ids)
       IS DISTINCT FROM
       (OLD.company_id,OLD.trace_id,OLD.proposed_skill_slug,OLD.proposed_name,
        OLD.proposed_description,OLD.proposed_body,OLD.skill_content_digest,
        OLD.proposed_memory_title,OLD.proposed_memory_body,OLD.proposed_memory_tags,
        OLD.proposed_by,OLD.verifier_identity_id,OLD.regression_eval_run_id,
        OLD.evidence_trace_ids,OLD.evidence_task_ids) THEN
        RAISE EXCEPTION 'verified trace skill candidate/evidence is immutable; propose a successor';
    END IF;
    IF OLD.reviewer_identity_id IS NOT NULL AND NEW.reviewer_identity_id IS DISTINCT FROM OLD.reviewer_identity_id THEN
        RAISE EXCEPTION 'trace skill reviewer identity is immutable';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER trace_skill_verified_candidate_immutable BEFORE UPDATE ON trace_skill_promotions
    FOR EACH ROW EXECUTE FUNCTION trace_skill_verified_candidate_immutable();
