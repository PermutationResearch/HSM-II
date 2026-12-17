-- Governed Analytics: make the ontology binding explicit instead of relying on a free-form
-- ontology label alone.  Existing query versions remain immutable; a new version is required
-- when the permitted entity or relationship scope changes.

ALTER TABLE company_analytics_query_versions
    ADD COLUMN ontology_entities JSONB NOT NULL DEFAULT '[]'::jsonb,
    ADD COLUMN ontology_relationships JSONB NOT NULL DEFAULT '[]'::jsonb;

ALTER TABLE company_analytics_query_versions
    ADD CONSTRAINT company_analytics_query_versions_ontology_entities_check
        CHECK (jsonb_typeof(ontology_entities) = 'array'),
    ADD CONSTRAINT company_analytics_query_versions_ontology_relationships_check
        CHECK (jsonb_typeof(ontology_relationships) = 'array');

CREATE OR REPLACE FUNCTION company_analytics_query_ontology_insert_guard()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF jsonb_array_length(NEW.ontology_entities) = 0 THEN
        RAISE EXCEPTION 'approved analytics query versions require at least one ontology entity'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE TRIGGER company_analytics_query_ontology_insert_guard_trg
    BEFORE INSERT ON company_analytics_query_versions
    FOR EACH ROW EXECUTE FUNCTION company_analytics_query_ontology_insert_guard();

COMMENT ON COLUMN company_analytics_query_versions.ontology_entities IS
    'Explicit ontology entity keys permitted by this immutable query version.';
COMMENT ON COLUMN company_analytics_query_versions.ontology_relationships IS
    'Explicit ontology relationship keys permitted by this immutable query version.';
