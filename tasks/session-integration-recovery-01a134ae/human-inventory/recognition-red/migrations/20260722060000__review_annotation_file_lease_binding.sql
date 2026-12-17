-- Bind review annotations to the exact file-lease incarnation the reviewed
-- snapshot was taken under (bead hsm-fle, ABA boundary).
--
-- file_lease_generation mirrors Snapshot::generation (the path-scoped lease
-- generation). file_lease_fence_digest is the non-authoritative SHA-256
-- fingerprint of the lease fence; the raw fence is a renew/release capability
-- and must never be persisted or receipted.
--
-- Legacy rows predate lease binding. Their workspace_generation column was
-- historically compared against Snapshot::generation, so it deterministically
-- backfills file_lease_generation. No fence evidence exists for them: the
-- explicit 'legacy-unbound' sentinel records that absence. It can never equal
-- a real 64-hex fingerprint, so legacy rows fail closed on fence
-- revalidation instead of inventing authority.
ALTER TABLE company_os_review_annotations
    ADD COLUMN file_lease_generation BIGINT,
    ADD COLUMN file_lease_fence_digest TEXT;

UPDATE company_os_review_annotations
SET file_lease_generation = workspace_generation,
    file_lease_fence_digest = 'legacy-unbound';

ALTER TABLE company_os_review_annotations
    ALTER COLUMN file_lease_generation SET NOT NULL,
    ALTER COLUMN file_lease_fence_digest SET NOT NULL,
    ADD CONSTRAINT ck_review_annotations_lease_generation
        CHECK (file_lease_generation >= 0),
    ADD CONSTRAINT ck_review_annotations_fence_digest
        CHECK (file_lease_fence_digest = 'legacy-unbound'
               OR file_lease_fence_digest ~ '^[0-9a-f]{64}$');
