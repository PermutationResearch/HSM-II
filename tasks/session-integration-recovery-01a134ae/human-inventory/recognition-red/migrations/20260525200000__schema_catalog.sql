-- Agent-facing schema catalog: structure + semantic metadata + evolution snapshots.

CREATE TABLE IF NOT EXISTS schema_catalog_sources (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id      UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    name            TEXT NOT NULL,
    kind            TEXT NOT NULL DEFAULT 'company_os',
    description     TEXT NOT NULL DEFAULT '',
    connection_hint TEXT NOT NULL DEFAULT '',
    last_synced_at  TIMESTAMPTZ,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT schema_catalog_sources_kind_chk CHECK (kind IN ('company_os', 'external')),
    CONSTRAINT uq_schema_catalog_source_name UNIQUE (company_id, name)
);

CREATE INDEX IF NOT EXISTS idx_schema_catalog_sources_company
    ON schema_catalog_sources(company_id, updated_at DESC);

CREATE TABLE IF NOT EXISTS schema_catalog_tables (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id      UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    source_id       UUID NOT NULL REFERENCES schema_catalog_sources(id) ON DELETE CASCADE,
    table_schema    TEXT NOT NULL,
    table_name      TEXT NOT NULL,
    business_name   TEXT NOT NULL DEFAULT '',
    description     TEXT NOT NULL DEFAULT '',
    domain_role     TEXT NOT NULL DEFAULT '',
    tags            JSONB NOT NULL DEFAULT '[]',
    row_estimate    BIGINT,
    synced_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT uq_schema_catalog_table UNIQUE (source_id, table_schema, table_name)
);

CREATE INDEX IF NOT EXISTS idx_schema_catalog_tables_company
    ON schema_catalog_tables(company_id, table_schema, table_name);
CREATE INDEX IF NOT EXISTS idx_schema_catalog_tables_search
    ON schema_catalog_tables USING gin (
        to_tsvector('english', coalesce(business_name,'') || ' ' || coalesce(description,'') || ' ' || table_name)
    );

CREATE TABLE IF NOT EXISTS schema_catalog_columns (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    table_id            UUID NOT NULL REFERENCES schema_catalog_tables(id) ON DELETE CASCADE,
    column_name         TEXT NOT NULL,
    data_type           TEXT NOT NULL,
    is_nullable         BOOLEAN NOT NULL DEFAULT true,
    ordinal_position    INTEGER NOT NULL DEFAULT 0,
    business_description TEXT NOT NULL DEFAULT '',
    semantic_tags       JSONB NOT NULL DEFAULT '[]',
    is_likely_pii       BOOLEAN NOT NULL DEFAULT false,
    CONSTRAINT uq_schema_catalog_column UNIQUE (table_id, column_name)
);

CREATE INDEX IF NOT EXISTS idx_schema_catalog_columns_table
    ON schema_catalog_columns(table_id, ordinal_position);

CREATE TABLE IF NOT EXISTS schema_catalog_snapshots (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id      UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    source_id       UUID NOT NULL REFERENCES schema_catalog_sources(id) ON DELETE CASCADE,
    fingerprint     TEXT NOT NULL,
    table_count     INTEGER NOT NULL DEFAULT 0,
    column_count    INTEGER NOT NULL DEFAULT 0,
    change_summary  TEXT NOT NULL DEFAULT '',
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_schema_catalog_snapshots_source
    ON schema_catalog_snapshots(source_id, created_at DESC);

CREATE TABLE IF NOT EXISTS schema_migration_changelog (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id      UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    version         TEXT NOT NULL,
    title           TEXT NOT NULL DEFAULT '',
    summary         TEXT NOT NULL DEFAULT '',
    migration_file  TEXT NOT NULL DEFAULT '',
    recorded_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT uq_schema_migration_changelog UNIQUE (company_id, version)
);

CREATE INDEX IF NOT EXISTS idx_schema_migration_changelog_company
    ON schema_migration_changelog(company_id, recorded_at DESC);

COMMENT ON TABLE schema_catalog_sources IS
    'Registered databases agents may query (Company OS ledger or approved external Postgres).';
COMMENT ON TABLE schema_catalog_tables IS
    'Table-level catalog with business semantics for agent search/describe/SQL tools.';
COMMENT ON TABLE schema_migration_changelog IS
    'Schema evolution timeline (migration versions) for agent context.';
