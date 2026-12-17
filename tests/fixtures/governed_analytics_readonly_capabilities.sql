-- Executed on the owned, fully migrated fixture before the runtime build.
-- Test effective PostgreSQL privileges, including inherited grants, without
-- reading company data or granting the test login another database role.
DO $$
DECLARE
    required_read RECORD;
    forbidden_read RECORD;
    relation_name TEXT;
BEGIN
    FOR required_read IN
        SELECT * FROM (VALUES
            ('company_business_sources', 'company_id'),
            ('company_business_sources', 'id'),
            ('company_orders', 'company_id'),
            ('company_orders', 'source_id'),
            ('company_orders', 'customer_external_id'),
            ('company_orders', 'status'),
            ('company_orders', 'total_amount'),
            ('company_orders', 'currency'),
            ('company_orders', 'last_seen_at'),
            ('company_orders', 'created_at'),
            ('company_customer_source_records', 'company_id'),
            ('company_customer_source_records', 'source_id'),
            ('company_customer_source_records', 'external_id'),
            ('company_customer_source_records', 'segment'),
            ('agent_bindings', 'id'),
            ('agent_bindings', 'company_id'),
            ('agent_bindings', 'label'),
            ('agent_bindings', 'runtime_kind'),
            ('agent_bindings', 'status'),
            ('company_business_retained_documents', 'company_id'),
            ('company_business_retained_documents', 'id'),
            ('company_business_retained_documents', 'snapshot_id'),
            ('company_business_retained_documents', 'document_id'),
            ('company_business_retained_documents', 'content_digest'),
            ('company_business_retained_documents', 'byte_length'),
            ('company_business_retained_documents', 'created_at')
        ) AS reads(relation_name, column_name)
    LOOP
        IF NOT pg_catalog.has_column_privilege(
            'hsm_company_readonly', 'public.' || required_read.relation_name,
            required_read.column_name, 'SELECT'
        ) THEN
            RAISE EXCEPTION 'readonly compiler prerequisite missing: %.%',
                required_read.relation_name, required_read.column_name;
        END IF;
    END LOOP;

    FOREACH relation_name IN ARRAY ARRAY[
        'company_business_sources', 'company_orders', 'agent_bindings',
        'company_business_retained_documents'
    ] LOOP
        IF pg_catalog.has_table_privilege(
            'hsm_company_readonly', 'public.' || relation_name, 'SELECT'
        ) THEN
            RAISE EXCEPTION 'readonly compiler grant widened to full table: %', relation_name;
        END IF;
    END LOOP;

    FOR forbidden_read IN
        SELECT * FROM (VALUES
            ('company_business_sources', 'config_summary'),
            ('company_orders', 'raw'),
            ('agent_bindings', 'endpoint'),
            ('agent_bindings', 'config'),
            ('company_business_retained_documents', 'content')
        ) AS reads(relation_name, column_name)
    LOOP
        IF pg_catalog.has_column_privilege(
            'hsm_company_readonly', 'public.' || forbidden_read.relation_name,
            forbidden_read.column_name, 'SELECT'
        ) THEN
            RAISE EXCEPTION 'readonly compiler grant exposed unrelated column: %.%',
                forbidden_read.relation_name, forbidden_read.column_name;
        END IF;
    END LOOP;
END
$$;
