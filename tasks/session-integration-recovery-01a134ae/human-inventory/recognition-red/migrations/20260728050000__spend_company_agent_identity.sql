-- Bind spend attribution to the immutable tenant agent identity. Historical
-- text-only rows deliberately remain unresolved: a current display name is not
-- evidence of who incurred old spend after rename or name reuse.
ALTER TABLE spend_events
    ADD COLUMN company_agent_id UUID,
    ADD COLUMN agent_identity_status TEXT GENERATED ALWAYS AS (
        CASE
            WHEN company_agent_id IS NOT NULL THEN 'bound'
            WHEN agent_ref IS NULL OR btrim(agent_ref) = '' THEN 'not_applicable'
            ELSE 'unresolved'
        END
    ) STORED;

ALTER TABLE spend_events
    ADD CONSTRAINT spend_events_company_agent_fk
    FOREIGN KEY (company_agent_id) REFERENCES company_agents(id) ON DELETE RESTRICT;

COMMENT ON COLUMN spend_events.company_agent_id IS
    'Immutable tenant company_agents.id captured when agent-attributed spend is recorded; historical text-only rows remain NULL.';
COMMENT ON COLUMN spend_events.agent_identity_status IS
    'Derived identity state: bound, not_applicable, or unresolved. Unresolved current-month rows fail closed at hard per-agent admission.';

CREATE INDEX idx_spend_company_agent_time
    ON spend_events(company_id, company_agent_id, created_at DESC)
    WHERE company_agent_id IS NOT NULL;

CREATE INDEX idx_spend_unresolved_agent_time
    ON spend_events(company_id, created_at DESC)
    WHERE company_agent_id IS NULL AND agent_ref IS NOT NULL AND btrim(agent_ref) <> '';

-- Keep SQL owner/checkout resolution aligned with uuid::Uuid::parse_str. The
-- PostgreSQL UUID input accepts hyphenated and simple forms; normalize the two
-- additional textual wrappers accepted by the Rust parser.
CREATE OR REPLACE FUNCTION company_agent_ref_uuid(agent_ref TEXT)
RETURNS UUID AS $$
DECLARE
    candidate TEXT := btrim(agent_ref);
BEGIN
    IF candidate ~ '^[0-9A-Fa-f]{32}$' THEN
        RETURN candidate::uuid;
    ELSIF candidate ~ '^[0-9A-Fa-f]{8}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{12}$' THEN
        RETURN candidate::uuid;
    ELSIF candidate ~ '^urn:uuid:[0-9A-Fa-f]{8}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{12}$' THEN
        candidate := substring(candidate FROM 10);
    ELSIF candidate ~ '^\{[0-9A-Fa-f]{8}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{12}\}$' THEN
        candidate := substring(candidate FROM 2 FOR length(candidate) - 2);
    ELSE
        RETURN NULL;
    END IF;
    RETURN candidate::uuid;
EXCEPTION WHEN invalid_text_representation THEN
    RETURN NULL;
END $$ LANGUAGE plpgsql IMMUTABLE PARALLEL SAFE STRICT
SET search_path = pg_catalog, public;

CREATE OR REPLACE FUNCTION spend_events_validate_company_agent_identity()
RETURNS trigger AS $$
DECLARE
    canonical_name TEXT;
BEGIN
    IF TG_OP = 'UPDATE'
       AND (OLD.company_id IS DISTINCT FROM NEW.company_id
            OR OLD.company_agent_id IS DISTINCT FROM NEW.company_agent_id)
    THEN
        RAISE EXCEPTION 'spend event company-agent identity is immutable'
            USING ERRCODE = '23514';
    END IF;

    IF NEW.company_agent_id IS NULL THEN
        RETURN NEW;
    END IF;

    SELECT agent.name
      INTO canonical_name
      FROM public.company_agents agent
     WHERE agent.company_id = NEW.company_id
       AND agent.id = NEW.company_agent_id
     FOR SHARE;

    IF canonical_name IS NULL THEN
        RAISE EXCEPTION 'spend event company-agent identity is not in tenant'
            USING ERRCODE = '23503';
    END IF;

    -- `agent_ref` remains a backward-compatible display snapshot. Authority
    -- comes only from the UUID; populate a missing label without rewriting an
    -- explicitly supplied historical/display value.
    IF NEW.agent_ref IS NULL OR btrim(NEW.agent_ref) = '' THEN
        NEW.agent_ref := canonical_name;
    END IF;

    RETURN NEW;
END $$ LANGUAGE plpgsql
SET search_path = pg_catalog, public;

CREATE TRIGGER spend_events_company_agent_identity
BEFORE INSERT OR UPDATE OF company_id, company_agent_id ON spend_events
FOR EACH ROW EXECUTE FUNCTION spend_events_validate_company_agent_identity();
