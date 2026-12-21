-- Trustworthy review-annotation persistence (bead hsm-fle).
--
-- Replace implicit content identity with a caller-supplied, tenant-scoped
-- idempotency key and make the inert annotation lifecycle explicit.  These
-- states describe delivery readiness only; neither state grants approval,
-- mutation, task, verification, or promotion authority.

ALTER TABLE company_os_review_annotations
    ADD COLUMN idempotency_key TEXT,
    ADD COLUMN lifecycle_state TEXT,
    ADD COLUMN submission_idempotency_key TEXT,
    ADD COLUMN submitted_at TIMESTAMPTZ;

-- Rows written before this migration were immediately authored, so preserve
-- them as submitted and give them deterministic legacy keys.
UPDATE company_os_review_annotations
SET idempotency_key = 'legacy:' || id::text,
    lifecycle_state = 'submitted',
    submission_idempotency_key = 'legacy-submit:' || id::text,
    submitted_at = created_at;

ALTER TABLE company_os_review_annotations
    ALTER COLUMN idempotency_key SET NOT NULL,
    ALTER COLUMN lifecycle_state SET NOT NULL,
    ALTER COLUMN lifecycle_state SET DEFAULT 'draft',
    ADD CONSTRAINT review_annotations_idempotency_key_chk
        CHECK (
            octet_length(idempotency_key) BETWEEN 1 AND 128
            AND idempotency_key ~ '^[!-~]+$'
        ),
    ADD CONSTRAINT review_annotations_submission_key_chk
        CHECK (
            submission_idempotency_key IS NULL
            OR (
                octet_length(submission_idempotency_key) BETWEEN 1 AND 128
                AND submission_idempotency_key ~ '^[!-~]+$'
            )
        ),
    ADD CONSTRAINT review_annotations_lifecycle_chk
        CHECK (
            (lifecycle_state = 'draft'
             AND submission_idempotency_key IS NULL
             AND submitted_at IS NULL)
            OR
            (lifecycle_state = 'submitted'
             AND submission_idempotency_key IS NOT NULL
             AND submitted_at IS NOT NULL)
        );

DROP INDEX uq_review_annotations_identity;

CREATE UNIQUE INDEX uq_review_annotations_idempotency
    ON company_os_review_annotations (company_id, idempotency_key);

CREATE UNIQUE INDEX uq_review_annotations_submission_idempotency
    ON company_os_review_annotations (company_id, submission_idempotency_key)
    WHERE submission_idempotency_key IS NOT NULL;
