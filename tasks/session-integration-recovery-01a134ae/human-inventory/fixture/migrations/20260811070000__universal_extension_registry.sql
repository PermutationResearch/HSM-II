-- Universal extension registry projection over the existing trust table.
--
-- `company_extensions` remains the sole installation/trust authority. The
-- canonical manifest is retained so registry reads and capability-token
-- checks use the same signed identity that was staged and reviewed; this does
-- not create a second registry.

ALTER TABLE company_extensions
    ADD COLUMN IF NOT EXISTS manifest JSONB NOT NULL DEFAULT '{}'::jsonb;

-- Extend the existing identity trigger so the stored contract and requested
-- capability set cannot drift after staging. Grants/status/acknowledgement
-- remain the only mutable trust projections.
CREATE OR REPLACE FUNCTION company_extensions_identity_immutable()
RETURNS TRIGGER AS $$
BEGIN
    IF NEW.extension_id <> OLD.extension_id
       OR NEW.version <> OLD.version
       OR NEW.manifest_hash <> OLD.manifest_hash
       OR NEW.publisher <> OLD.publisher
       OR NEW.signer IS DISTINCT FROM OLD.signer
       OR NEW.signature IS DISTINCT FROM OLD.signature
       OR NEW.provenance IS DISTINCT FROM OLD.provenance
       OR NEW.requested_capabilities IS DISTINCT FROM OLD.requested_capabilities
       OR NEW.manifest IS DISTINCT FROM OLD.manifest THEN
        RAISE EXCEPTION 'extension identity and staged contract are immutable';
    END IF;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1
          FROM information_schema.columns
         WHERE table_schema = 'public'
           AND table_name = 'company_extensions'
           AND column_name = 'manifest'
    ) THEN
        RAISE EXCEPTION 'company_extensions.manifest registry projection column is missing';
    END IF;
END;
$$;
