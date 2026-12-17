-- Durable, append-only replay events for the feature-gated RegionRuntime
-- candidate (bead hsm-3c8). Company OS owns this ledger; the upstream runtime
-- is never trusted as the persistence authority.

CREATE TABLE company_os_region_events (
    company_id UUID NOT NULL,
    region_id UUID NOT NULL,
    event_seq BIGINT NOT NULL CHECK (event_seq > 0),
    label TEXT NOT NULL CHECK (char_length(btrim(label)) BETWEEN 1 AND 256),
    payload JSONB NOT NULL CHECK (pg_column_size(payload) <= 65536),
    event_digest TEXT NOT NULL CHECK (event_digest ~ '^[0-9a-f]{64}$'),
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, region_id, event_seq),
    FOREIGN KEY (company_id, region_id)
        REFERENCES company_os_region_identity(company_id, region_id)
        ON DELETE CASCADE
);

CREATE OR REPLACE FUNCTION company_os_region_events_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    -- Preserve supported company erasure. During a company cascade the tenant
    -- parent is already absent; ordinary direct event deletion is forbidden.
    IF TG_OP = 'DELETE' AND NOT EXISTS (
        SELECT 1 FROM companies WHERE id = OLD.company_id
    ) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'company_os_region_events is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

CREATE TRIGGER company_os_region_events_append_only_trg
    BEFORE UPDATE OR DELETE ON company_os_region_events
    FOR EACH ROW EXECUTE FUNCTION company_os_region_events_forbid_mutation();

REVOKE ALL ON FUNCTION company_os_region_events_forbid_mutation() FROM PUBLIC;

COMMENT ON TABLE company_os_region_events IS
    'Company OS-owned append-only RegionRuntime replay sequence; conflict mismatches fail closed in the writer.';
