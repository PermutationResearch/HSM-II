-- Immutable, bounded exposure evidence for the advisory Flywheel selector.
--
-- Candidate rows are inserted before their slate header under a deferred
-- tenant FK. Inserting the header validates and seals the complete slate;
-- after that point the candidate insert trigger refuses extensions. Neither
-- table grants execution, claim, lease, or admission authority.

-- A slate header is evidence about one exact decision context, not merely a
-- tenant-local decision UUID. This key lets the FK below bind the selected
-- task and selector version to the immutable decision row as one unit.
CREATE UNIQUE INDEX uq_company_flywheel_selection_decisions_slate_context
    ON company_flywheel_selection_decisions(company_id,id,task_id,selector_version);

CREATE TABLE company_flywheel_selection_slates (
    id                          UUID PRIMARY KEY,
    company_id                  UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    decision_id                 UUID NOT NULL,
    selected_task_id            UUID NOT NULL,
    selected_rank               SMALLINT NOT NULL,
    selector_version            TEXT NOT NULL,
    evaluated_at                TIMESTAMPTZ NOT NULL,
    eligible_candidate_count    INTEGER NOT NULL,
    returned_candidate_count    SMALLINT NOT NULL,
    advisory_only               BOOLEAN NOT NULL DEFAULT true,
    created_at                  TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_flywheel_selection_slates_decision_context_fk
        FOREIGN KEY(company_id,decision_id,selected_task_id,selector_version)
        REFERENCES company_flywheel_selection_decisions(
            company_id,id,task_id,selector_version
        ),
    CONSTRAINT company_flywheel_selection_slates_task_fk
        FOREIGN KEY(company_id,selected_task_id) REFERENCES tasks(company_id,id),
    CONSTRAINT company_flywheel_selection_slates_count_chk CHECK (
        returned_candidate_count BETWEEN 1 AND 50
        AND eligible_candidate_count = returned_candidate_count
    ),
    CONSTRAINT company_flywheel_selection_slates_rank_chk CHECK (
        selected_rank BETWEEN 1 AND returned_candidate_count
    ),
    CONSTRAINT company_flywheel_selection_slates_version_chk
        CHECK (btrim(selector_version) <> ''),
    CONSTRAINT company_flywheel_selection_slates_advisory_chk
        CHECK (advisory_only)
);

CREATE UNIQUE INDEX uq_company_flywheel_selection_slates_company_id
    ON company_flywheel_selection_slates(company_id,id);
CREATE UNIQUE INDEX uq_company_flywheel_selection_slates_decision
    ON company_flywheel_selection_slates(company_id,decision_id);
CREATE INDEX idx_company_flywheel_selection_slates_company_evaluated
    ON company_flywheel_selection_slates(company_id,evaluated_at DESC,id DESC);

CREATE TABLE company_flywheel_selection_slate_candidates (
    id                          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id                  UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    slate_id                    UUID NOT NULL,
    task_id                     UUID NOT NULL,
    rank                        SMALLINT NOT NULL,
    selected                    BOOLEAN NOT NULL,
    agent_ref                   TEXT,
    score                       BIGINT NOT NULL,
    score_components            JSONB NOT NULL,
    score_components_digest     TEXT NOT NULL,
    required_skills             JSONB NOT NULL,
    matched_skills              JSONB NOT NULL,
    capability_fit              TEXT NOT NULL,
    evidence_status             TEXT NOT NULL,
    evidence_snapshot_digest    TEXT,
    selector_version            TEXT NOT NULL,
    evaluated_at                TIMESTAMPTZ NOT NULL,
    advisory_only               BOOLEAN NOT NULL DEFAULT true,
    created_at                  TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_flywheel_slate_candidates_slate_fk
        FOREIGN KEY(company_id,slate_id)
        REFERENCES company_flywheel_selection_slates(company_id,id)
        DEFERRABLE INITIALLY DEFERRED,
    CONSTRAINT company_flywheel_slate_candidates_task_fk
        FOREIGN KEY(company_id,task_id) REFERENCES tasks(company_id,id),
    CONSTRAINT company_flywheel_slate_candidates_rank_chk CHECK (rank BETWEEN 1 AND 50),
    CONSTRAINT company_flywheel_slate_candidates_components_chk
        CHECK (jsonb_typeof(score_components) = 'array'),
    CONSTRAINT company_flywheel_slate_candidates_skills_chk CHECK (
        jsonb_typeof(required_skills) = 'array'
        AND jsonb_typeof(matched_skills) = 'array'
    ),
    CONSTRAINT company_flywheel_slate_candidates_digest_chk
        CHECK (score_components_digest ~ '^[0-9a-f]{64}$'),
    CONSTRAINT company_flywheel_slate_candidates_fit_chk CHECK (
        capability_fit IN ('not_required','not_evaluated','exact','missing_required_skill')
    ),
    CONSTRAINT company_flywheel_slate_candidates_evidence_chk CHECK (
        evidence_status IN ('not_linked','missing','stale','current','invalid')
    ),
    CONSTRAINT company_flywheel_slate_candidates_evidence_digest_chk CHECK (
        evidence_snapshot_digest IS NULL
        OR evidence_snapshot_digest ~ '^[0-9a-f]{64}$'
    ),
    CONSTRAINT company_flywheel_slate_candidates_version_chk
        CHECK (btrim(selector_version) <> ''),
    CONSTRAINT company_flywheel_slate_candidates_advisory_chk
        CHECK (advisory_only),
    UNIQUE(company_id,slate_id,rank),
    UNIQUE(company_id,slate_id,task_id)
);

CREATE INDEX idx_company_flywheel_slate_candidates_company_task
    ON company_flywheel_selection_slate_candidates(company_id,task_id,evaluated_at DESC);
CREATE INDEX idx_company_flywheel_slate_candidates_company_agent
    ON company_flywheel_selection_slate_candidates(company_id,agent_ref,evaluated_at DESC);

CREATE OR REPLACE FUNCTION company_flywheel_slate_candidates_reject_sealed_insert()
RETURNS trigger AS $$
BEGIN
    -- Candidate-first persistence uses a deferred FK, so the header row does
    -- not exist yet for the first candidate. Serialize both candidate and
    -- header inserts on the same transaction-scoped key. Once a header wins
    -- and commits, a waiting candidate rechecks the now-sealed slate.
    PERFORM pg_advisory_xact_lock(
        hashtext(NEW.company_id::text),
        hashtext(NEW.slate_id::text)
    );
    IF EXISTS (
        SELECT 1 FROM company_flywheel_selection_slates slate
        WHERE slate.company_id=NEW.company_id AND slate.id=NEW.slate_id
    ) THEN
        RAISE EXCEPTION 'company_flywheel_selection_slate_candidates slate is sealed';
    END IF;
    RETURN NEW;
END $$ LANGUAGE plpgsql;

CREATE TRIGGER company_flywheel_slate_candidates_sealed_insert
BEFORE INSERT ON company_flywheel_selection_slate_candidates
FOR EACH ROW EXECUTE FUNCTION company_flywheel_slate_candidates_reject_sealed_insert();

CREATE OR REPLACE FUNCTION company_flywheel_selection_slates_validate_and_seal()
RETURNS trigger AS $$
DECLARE
    actual_count INTEGER;
    actual_selected_count INTEGER;
    actual_selected_task UUID;
    actual_selected_rank SMALLINT;
    actual_min_rank SMALLINT;
    actual_max_rank SMALLINT;
    inconsistent_count INTEGER;
BEGIN
    PERFORM pg_advisory_xact_lock(
        hashtext(NEW.company_id::text),
        hashtext(NEW.id::text)
    );
    SELECT count(*)::integer,
           count(*) FILTER (WHERE selected)::integer,
           (array_agg(task_id ORDER BY rank) FILTER (WHERE selected))[1],
           min(rank) FILTER (WHERE selected),
           min(rank),
           max(rank)
      INTO actual_count,actual_selected_count,actual_selected_task,actual_selected_rank,
           actual_min_rank,actual_max_rank
      FROM company_flywheel_selection_slate_candidates candidate
     WHERE candidate.company_id=NEW.company_id AND candidate.slate_id=NEW.id;

    SELECT count(*)::integer INTO inconsistent_count
      FROM company_flywheel_selection_slate_candidates candidate
     WHERE candidate.company_id=NEW.company_id AND candidate.slate_id=NEW.id
       AND (candidate.selector_version <> NEW.selector_version
            OR candidate.evaluated_at <> NEW.evaluated_at
            OR NOT candidate.advisory_only);

    IF actual_count <> NEW.returned_candidate_count
       OR actual_min_rank IS DISTINCT FROM 1
       OR actual_max_rank IS DISTINCT FROM NEW.returned_candidate_count
       OR actual_selected_count <> 1
       OR actual_selected_task IS DISTINCT FROM NEW.selected_task_id
       OR actual_selected_rank IS DISTINCT FROM NEW.selected_rank
       OR inconsistent_count <> 0 THEN
        RAISE EXCEPTION 'invalid or incomplete company_flywheel_selection_slates snapshot';
    END IF;
    RETURN NEW;
END $$ LANGUAGE plpgsql;

CREATE TRIGGER company_flywheel_selection_slates_validate
BEFORE INSERT ON company_flywheel_selection_slates
FOR EACH ROW EXECUTE FUNCTION company_flywheel_selection_slates_validate_and_seal();

CREATE OR REPLACE FUNCTION company_flywheel_selection_slates_forbid_mutation()
RETURNS trigger AS $$
BEGIN
    RAISE EXCEPTION 'company_flywheel_selection_slates is append-only';
END $$ LANGUAGE plpgsql;

CREATE TRIGGER company_flywheel_selection_slates_append_only
BEFORE UPDATE OR DELETE ON company_flywheel_selection_slates
FOR EACH ROW EXECUTE FUNCTION company_flywheel_selection_slates_forbid_mutation();

CREATE OR REPLACE FUNCTION company_flywheel_slate_candidates_forbid_mutation()
RETURNS trigger AS $$
BEGIN
    RAISE EXCEPTION 'company_flywheel_selection_slate_candidates is append-only';
END $$ LANGUAGE plpgsql;

CREATE TRIGGER company_flywheel_slate_candidates_append_only
BEFORE UPDATE OR DELETE ON company_flywheel_selection_slate_candidates
FOR EACH ROW EXECUTE FUNCTION company_flywheel_slate_candidates_forbid_mutation();

COMMENT ON TABLE company_flywheel_selection_slates IS
    'Immutable advisory selector exposure snapshots; never execution or admission authority.';
COMMENT ON TABLE company_flywheel_selection_slate_candidates IS
    'Selected and unselected candidates returned by one bounded selector evaluation.';
