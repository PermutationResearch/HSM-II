-- Make the canonical registry hash algorithm-explicit. Earlier host code
-- persisted the same SHA-256 bytes as bare hex; rollout authority deliberately
-- requires `sha256:<64 hex>` so cross-language consumers never guess an
-- algorithm. Identity remains immutable after this one bounded migration.

ALTER TABLE company_extensions
    DISABLE TRIGGER trg_company_extensions_identity_immutable;

UPDATE company_extensions
   SET manifest_hash = 'sha256:' || lower(manifest_hash)
 WHERE manifest_hash ~ '^[A-Fa-f0-9]{64}$';

ALTER TABLE company_extensions
    ENABLE TRIGGER trg_company_extensions_identity_immutable;

ALTER TABLE company_extensions
    DROP CONSTRAINT IF EXISTS company_extensions_manifest_hash_chk;

ALTER TABLE company_extensions
    ADD CONSTRAINT company_extensions_manifest_hash_chk
    CHECK (manifest_hash ~ '^sha256:[A-Fa-f0-9]{64}$') NOT VALID;

ALTER TABLE company_extensions
    VALIDATE CONSTRAINT company_extensions_manifest_hash_chk;
