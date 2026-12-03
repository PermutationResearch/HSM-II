-- Privacy-bounded active human-review effort. Approval queue latency remains in
-- company_approval_requests and is never substituted for active labor time.

CREATE UNIQUE INDEX IF NOT EXISTS uq_company_approval_requests_company_id_id
    ON company_approval_requests(company_id,id);

CREATE TABLE company_workflow_review_effort_receipts (
    id                    UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id            UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    workflow_id           UUID NOT NULL,
    workflow_version      TEXT NOT NULL,
    task_id               UUID NOT NULL,
    run_id                UUID,
    approval_request_id   UUID,
    reviewer_subject_hash TEXT NOT NULL,
    reviewer_role         TEXT NOT NULL,
    measurement_method    TEXT NOT NULL,
    active_started_at     TIMESTAMPTZ,
    active_ended_at       TIMESTAMPTZ,
    active_seconds        BIGINT NOT NULL,
    provenance            TEXT NOT NULL,
    confidence            TEXT NOT NULL,
    source_type           TEXT NOT NULL,
    source_id             TEXT NOT NULL,
    idempotency_key       TEXT NOT NULL,
    supersedes_id         UUID,
    retention_until       TIMESTAMPTZ NOT NULL,
    recorded_at           TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    metadata              JSONB NOT NULL DEFAULT '{}'::jsonb,

    CONSTRAINT workflow_review_effort_workflow_fk
        FOREIGN KEY(company_id,workflow_id)
        REFERENCES company_workflow_states(company_id,id) ON DELETE CASCADE,
    CONSTRAINT workflow_review_effort_task_fk
        FOREIGN KEY(company_id,task_id)
        REFERENCES tasks(company_id,id) ON DELETE CASCADE,
    CONSTRAINT workflow_review_effort_run_fk
        FOREIGN KEY(company_id,task_id,run_id)
        REFERENCES agent_runs(company_id,task_id,id) ON DELETE RESTRICT,
    CONSTRAINT workflow_review_effort_approval_fk
        FOREIGN KEY(company_id,approval_request_id)
        REFERENCES company_approval_requests(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT workflow_review_effort_supersedes_fk
        FOREIGN KEY(company_id,supersedes_id)
        REFERENCES company_workflow_review_effort_receipts(company_id,id),
    CONSTRAINT uq_workflow_review_effort_company_id UNIQUE(company_id,id),
    CONSTRAINT uq_workflow_review_effort_idempotency UNIQUE(company_id,idempotency_key),
    CONSTRAINT uq_workflow_review_effort_source UNIQUE(company_id,source_type,source_id),
    CONSTRAINT workflow_review_effort_version_chk
        CHECK (btrim(workflow_version)<>''),
    CONSTRAINT workflow_review_effort_reviewer_hash_chk
        CHECK (reviewer_subject_hash ~ '^[0-9a-f]{64}$'),
    CONSTRAINT workflow_review_effort_reviewer_role_chk
        CHECK (btrim(reviewer_role)<>'' AND char_length(reviewer_role)<=100),
    CONSTRAINT workflow_review_effort_method_chk
        CHECK (measurement_method IN ('explicit_timer','operator_entered','imported_duration')),
    CONSTRAINT workflow_review_effort_duration_chk CHECK (
        active_seconds>0 AND active_seconds<=86400
        AND (
            (active_started_at IS NULL AND active_ended_at IS NULL
                AND measurement_method='operator_entered')
            OR
            (active_started_at IS NOT NULL AND active_ended_at>active_started_at
                AND active_seconds=round(extract(epoch FROM active_ended_at-active_started_at)))
        )
    ),
    CONSTRAINT workflow_review_effort_provenance_chk
        CHECK (provenance IN ('observed','operator_supplied','imported')),
    CONSTRAINT workflow_review_effort_confidence_chk
        CHECK (confidence IN ('verified','high','medium','low','unknown')),
    CONSTRAINT workflow_review_effort_source_chk CHECK (
        btrim(source_type)<>'' AND btrim(source_id)<>''
        AND btrim(idempotency_key)<>'' AND char_length(idempotency_key)<=256
    ),
    CONSTRAINT workflow_review_effort_retention_chk
        CHECK (retention_until>recorded_at AND retention_until<=recorded_at+interval '2 years'),
    CONSTRAINT workflow_review_effort_metadata_chk CHECK (
        jsonb_typeof(metadata)='object'
        AND NOT (metadata ?| ARRAY[
            'keystrokes','key_events','window_title','clipboard','screen_capture','raw_activity'
        ])
    ),
    CONSTRAINT workflow_review_effort_supersedes_self_chk
        CHECK (supersedes_id IS NULL OR supersedes_id<>id)
);

CREATE INDEX idx_workflow_review_effort_window
    ON company_workflow_review_effort_receipts(
        company_id,workflow_id,workflow_version,active_started_at,recorded_at
    );
CREATE INDEX idx_workflow_review_effort_approval
    ON company_workflow_review_effort_receipts(company_id,approval_request_id)
    WHERE approval_request_id IS NOT NULL;

CREATE OR REPLACE FUNCTION company_workflow_review_effort_guard()
RETURNS trigger AS $$
DECLARE prior company_workflow_review_effort_receipts%ROWTYPE;
BEGIN
    IF TG_OP IN ('UPDATE','DELETE') THEN
        IF TG_OP='DELETE' AND NOT EXISTS(
            SELECT 1 FROM companies WHERE id=OLD.company_id
        ) THEN RETURN OLD; END IF;
        RAISE EXCEPTION 'human-review effort receipts are append-only'
            USING ERRCODE='23514';
    END IF;

    PERFORM pg_advisory_xact_lock(
        hashtext('hsm.workflow-review-effort.v1'),
        hashtext(NEW.company_id::text||':'||NEW.reviewer_subject_hash||':'||NEW.task_id::text)
    );
    IF NEW.active_started_at IS NOT NULL AND EXISTS(
        SELECT 1 FROM company_workflow_review_effort_receipts receipt
         WHERE receipt.company_id=NEW.company_id
           AND receipt.reviewer_subject_hash=NEW.reviewer_subject_hash
           AND receipt.task_id=NEW.task_id
           AND receipt.active_started_at IS NOT NULL
           AND receipt.id IS DISTINCT FROM NEW.supersedes_id
           AND tstzrange(receipt.active_started_at,receipt.active_ended_at,'[)')
               && tstzrange(NEW.active_started_at,NEW.active_ended_at,'[)')
           AND NOT EXISTS(
               SELECT 1 FROM company_workflow_review_effort_receipts correction
                WHERE correction.company_id=receipt.company_id
                  AND correction.supersedes_id=receipt.id
           )
    ) THEN
        RAISE EXCEPTION 'overlapping active review intervals require an append-only correction'
            USING ERRCODE='23514';
    END IF;
    IF NEW.supersedes_id IS NOT NULL THEN
        SELECT * INTO STRICT prior
          FROM company_workflow_review_effort_receipts
         WHERE company_id=NEW.company_id AND id=NEW.supersedes_id
         FOR SHARE;
        IF prior.workflow_id<>NEW.workflow_id OR prior.task_id<>NEW.task_id
           OR prior.run_id IS DISTINCT FROM NEW.run_id
           OR prior.reviewer_subject_hash<>NEW.reviewer_subject_hash THEN
            RAISE EXCEPTION 'correction must preserve workflow, task, run, and reviewer identity'
                USING ERRCODE='23514';
        END IF;
        IF EXISTS(
            SELECT 1 FROM company_workflow_review_effort_receipts correction
             WHERE correction.company_id=NEW.company_id
               AND correction.supersedes_id=NEW.supersedes_id
        ) THEN
            RAISE EXCEPTION 'review effort receipt already has a correction'
                USING ERRCODE='23514';
        END IF;
    END IF;
    RETURN NEW;
END $$ LANGUAGE plpgsql SET search_path=pg_catalog,public;

CREATE TRIGGER workflow_review_effort_guard
    BEFORE INSERT OR UPDATE OR DELETE ON company_workflow_review_effort_receipts
    FOR EACH ROW EXECUTE FUNCTION company_workflow_review_effort_guard();

ALTER TABLE company_workflow_review_effort_receipts ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON company_workflow_review_effort_receipts
    USING(company_id=app_current_company_id()) WITH CHECK(company_id=app_current_company_id());
REVOKE ALL ON company_workflow_review_effort_receipts FROM PUBLIC;
GRANT SELECT,INSERT ON company_workflow_review_effort_receipts TO hsm_company_runtime;
GRANT SELECT ON company_workflow_review_effort_receipts TO hsm_company_readonly;
REVOKE ALL ON FUNCTION company_workflow_review_effort_guard() FROM PUBLIC;

COMMENT ON TABLE company_workflow_review_effort_receipts IS
    'Privacy-bounded active review effort only; approval queue elapsed time is separate evidence.';
