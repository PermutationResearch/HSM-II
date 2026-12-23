-- Run with psql -X -v ON_ERROR_STOP=1 against a migrated test database.
BEGIN;
INSERT INTO companies(slug,display_name) VALUES
    ('grant-test-' || gen_random_uuid(), 'Grant test A') RETURNING id AS tenant_a \gset
INSERT INTO companies(slug,display_name) VALUES
    ('grant-test-' || gen_random_uuid(), 'Grant test B') RETURNING id AS tenant_b \gset
INSERT INTO company_ccir_conditions(company_id, condition_key, reason, action, created_by)
VALUES (:'tenant_b', 'other', 'test', 'advise', 'test');
SET LOCAL ROLE hsm_company_runtime;
SELECT company_set_tenant_context(:'tenant_a');
INSERT INTO company_ccir_conditions(company_id, condition_key, reason, action, created_by)
VALUES (:'tenant_a', 'local', 'test', 'advise', 'test');
UPDATE company_ccir_conditions SET armed=false WHERE condition_key='local';
SELECT set_config('test.other_company', :'tenant_b', true);
DO $$
DECLARE
    t text;
BEGIN
    IF (SELECT count(*) FROM company_ccir_conditions) <> 1 OR
       NOT EXISTS (SELECT FROM company_ccir_conditions WHERE condition_key='local' AND NOT armed) THEN
        RAISE EXCEPTION 'runtime could not access only its own condition';
    END IF;
    BEGIN
        INSERT INTO company_ccir_conditions(company_id, condition_key, reason, action, created_by)
        VALUES (current_setting('test.other_company')::uuid, 'forbidden', 'test', 'advise', 'test');
        RAISE EXCEPTION 'cross-company insert succeeded';
    EXCEPTION WHEN insufficient_privilege THEN NULL;
    END;
    BEGIN
        UPDATE company_ccir_conditions SET created_by='forbidden';
        RAISE EXCEPTION 'runtime could rewrite the creator';
    EXCEPTION WHEN insufficient_privilege THEN NULL;
    END;
    FOREACH t IN ARRAY ARRAY['company_ccir_conditions', 'company_customer_source_records',
        'company_agent_substrate_environments', 'company_agent_substrate_operations',
        'company_agent_substrate_operation_events', 'company_agent_substrate_processes', 'run_nudges']
    LOOP
        IF NOT row_security_active(t::regclass) OR has_table_privilege(t, 'DELETE, UPDATE')
            OR NOT has_table_privilege(t, 'SELECT') OR NOT has_table_privilege(t, 'INSERT') THEN
            RAISE EXCEPTION 'unexpected runtime access on %', t;
        END IF;
    END LOOP;
END $$;
ROLLBACK;
