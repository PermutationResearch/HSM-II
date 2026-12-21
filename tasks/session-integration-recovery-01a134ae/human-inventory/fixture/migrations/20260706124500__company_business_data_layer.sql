-- Company Intelligence Data Layer v1.
-- Canonical business entities, sync receipts, definitions, quality checks,
-- and analytics signals. This is additive: external CRM/ERP/finance/support
-- connectors can write here without replacing the operational task ledger.

CREATE TABLE IF NOT EXISTS company_business_sources (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    connector_id        UUID REFERENCES company_connectors(id) ON DELETE SET NULL,
    source_kind         TEXT NOT NULL,
    name                TEXT NOT NULL,
    status              TEXT NOT NULL DEFAULT 'configured',
    sync_mode           TEXT NOT NULL DEFAULT 'manual',
    config_summary      JSONB NOT NULL DEFAULT '{}'::jsonb,
    last_sync_at        TIMESTAMPTZ,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (source_kind IN ('crm','erp','finance','orders','inventory','support','warehouse','manual')),
    CHECK (status IN ('configured','healthy','degraded','paused','error')),
    CHECK (sync_mode IN ('manual','scheduled','webhook','external_adapter','connector'))
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_company_business_sources_unique
    ON company_business_sources(company_id, source_kind, name);

CREATE INDEX IF NOT EXISTS idx_company_business_sources_company
    ON company_business_sources(company_id, updated_at DESC);

CREATE TABLE IF NOT EXISTS company_data_sync_runs (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    source_id           UUID REFERENCES company_business_sources(id) ON DELETE SET NULL,
    source_kind         TEXT NOT NULL,
    status              TEXT NOT NULL DEFAULT 'queued',
    entity_counts       JSONB NOT NULL DEFAULT '{}'::jsonb,
    sample_payload      JSONB NOT NULL DEFAULT '{}'::jsonb,
    actor               TEXT NOT NULL DEFAULT 'system',
    error               TEXT,
    started_at          TIMESTAMPTZ,
    finished_at         TIMESTAMPTZ,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (source_kind IN ('crm','erp','finance','orders','inventory','support','warehouse','manual')),
    CHECK (status IN ('queued','running','succeeded','partial','failed'))
);

CREATE INDEX IF NOT EXISTS idx_company_data_sync_runs_company
    ON company_data_sync_runs(company_id, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_company_data_sync_runs_source
    ON company_data_sync_runs(source_id, created_at DESC);

CREATE TABLE IF NOT EXISTS company_customers (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    source_id           UUID REFERENCES company_business_sources(id) ON DELETE SET NULL,
    external_id         TEXT,
    name                TEXT NOT NULL,
    email               TEXT,
    segment             TEXT,
    status              TEXT,
    lifetime_value      DOUBLE PRECISION,
    raw                 JSONB NOT NULL DEFAULT '{}'::jsonb,
    last_seen_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT now()
);

ALTER TABLE company_customers
    ADD COLUMN IF NOT EXISTS source_id UUID REFERENCES company_business_sources(id) ON DELETE SET NULL,
    ADD COLUMN IF NOT EXISTS external_ref TEXT,
    ADD COLUMN IF NOT EXISTS external_id TEXT,
    ADD COLUMN IF NOT EXISTS lifetime_value DOUBLE PRECISION,
    ADD COLUMN IF NOT EXISTS raw JSONB NOT NULL DEFAULT '{}'::jsonb,
    ADD COLUMN IF NOT EXISTS last_seen_at TIMESTAMPTZ NOT NULL DEFAULT now();

UPDATE company_customers
SET external_id = external_ref
WHERE external_id IS NULL
  AND external_ref IS NOT NULL;

CREATE UNIQUE INDEX IF NOT EXISTS idx_company_customers_external
    ON company_customers(company_id, source_id, external_id)
    WHERE external_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_company_customers_company
    ON company_customers(company_id, updated_at DESC);

CREATE TABLE IF NOT EXISTS company_products (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    source_id           UUID REFERENCES company_business_sources(id) ON DELETE SET NULL,
    external_id         TEXT,
    sku                 TEXT,
    name                TEXT NOT NULL,
    category            TEXT,
    status              TEXT,
    unit_price          DOUBLE PRECISION,
    inventory_on_hand   DOUBLE PRECISION,
    raw                 JSONB NOT NULL DEFAULT '{}'::jsonb,
    last_seen_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT now()
);

ALTER TABLE company_products
    ADD COLUMN IF NOT EXISTS source_id UUID REFERENCES company_business_sources(id) ON DELETE SET NULL,
    ADD COLUMN IF NOT EXISTS external_id TEXT,
    ADD COLUMN IF NOT EXISTS sku TEXT,
    ADD COLUMN IF NOT EXISTS category TEXT,
    ADD COLUMN IF NOT EXISTS status TEXT,
    ADD COLUMN IF NOT EXISTS unit_price DOUBLE PRECISION,
    ADD COLUMN IF NOT EXISTS inventory_on_hand DOUBLE PRECISION,
    ADD COLUMN IF NOT EXISTS raw JSONB NOT NULL DEFAULT '{}'::jsonb,
    ADD COLUMN IF NOT EXISTS last_seen_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    ADD COLUMN IF NOT EXISTS updated_at TIMESTAMPTZ NOT NULL DEFAULT now();

CREATE UNIQUE INDEX IF NOT EXISTS idx_company_products_external
    ON company_products(company_id, source_id, external_id)
    WHERE external_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_company_products_company
    ON company_products(company_id, updated_at DESC);

CREATE TABLE IF NOT EXISTS company_suppliers (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    source_id           UUID REFERENCES company_business_sources(id) ON DELETE SET NULL,
    external_id         TEXT,
    name                TEXT NOT NULL,
    status              TEXT,
    risk_score          DOUBLE PRECISION,
    raw                 JSONB NOT NULL DEFAULT '{}'::jsonb,
    last_seen_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT now()
);

ALTER TABLE company_suppliers
    ADD COLUMN IF NOT EXISTS source_id UUID REFERENCES company_business_sources(id) ON DELETE SET NULL,
    ADD COLUMN IF NOT EXISTS external_id TEXT,
    ADD COLUMN IF NOT EXISTS status TEXT,
    ADD COLUMN IF NOT EXISTS risk_score DOUBLE PRECISION,
    ADD COLUMN IF NOT EXISTS raw JSONB NOT NULL DEFAULT '{}'::jsonb,
    ADD COLUMN IF NOT EXISTS last_seen_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    ADD COLUMN IF NOT EXISTS updated_at TIMESTAMPTZ NOT NULL DEFAULT now();

CREATE UNIQUE INDEX IF NOT EXISTS idx_company_suppliers_external
    ON company_suppliers(company_id, source_id, external_id)
    WHERE external_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_company_suppliers_company
    ON company_suppliers(company_id, updated_at DESC);

CREATE TABLE IF NOT EXISTS company_orders (
    id                   UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id           UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    source_id            UUID REFERENCES company_business_sources(id) ON DELETE SET NULL,
    external_id          TEXT,
    customer_external_id TEXT,
    status               TEXT,
    total_amount         DOUBLE PRECISION,
    currency             TEXT NOT NULL DEFAULT 'USD',
    raw                  JSONB NOT NULL DEFAULT '{}'::jsonb,
    last_seen_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at           TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at           TIMESTAMPTZ NOT NULL DEFAULT now()
);

ALTER TABLE company_orders
    ADD COLUMN IF NOT EXISTS source_id UUID REFERENCES company_business_sources(id) ON DELETE SET NULL,
    ADD COLUMN IF NOT EXISTS external_id TEXT,
    ADD COLUMN IF NOT EXISTS customer_external_id TEXT,
    ADD COLUMN IF NOT EXISTS status TEXT,
    ADD COLUMN IF NOT EXISTS total_amount DOUBLE PRECISION,
    ADD COLUMN IF NOT EXISTS currency TEXT NOT NULL DEFAULT 'USD',
    ADD COLUMN IF NOT EXISTS raw JSONB NOT NULL DEFAULT '{}'::jsonb,
    ADD COLUMN IF NOT EXISTS last_seen_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    ADD COLUMN IF NOT EXISTS updated_at TIMESTAMPTZ NOT NULL DEFAULT now();

CREATE UNIQUE INDEX IF NOT EXISTS idx_company_orders_external
    ON company_orders(company_id, source_id, external_id)
    WHERE external_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_company_orders_company
    ON company_orders(company_id, updated_at DESC);

CREATE INDEX IF NOT EXISTS idx_company_orders_status
    ON company_orders(company_id, status);

CREATE TABLE IF NOT EXISTS company_tickets (
    id                   UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id           UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    source_id            UUID REFERENCES company_business_sources(id) ON DELETE SET NULL,
    external_id          TEXT,
    customer_external_id TEXT,
    subject              TEXT NOT NULL,
    status               TEXT,
    priority             TEXT,
    sentiment            TEXT,
    raw                  JSONB NOT NULL DEFAULT '{}'::jsonb,
    last_seen_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at           TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at           TIMESTAMPTZ NOT NULL DEFAULT now()
);

ALTER TABLE company_tickets
    ADD COLUMN IF NOT EXISTS source_id UUID REFERENCES company_business_sources(id) ON DELETE SET NULL,
    ADD COLUMN IF NOT EXISTS external_id TEXT,
    ADD COLUMN IF NOT EXISTS customer_external_id TEXT,
    ADD COLUMN IF NOT EXISTS status TEXT,
    ADD COLUMN IF NOT EXISTS priority TEXT,
    ADD COLUMN IF NOT EXISTS sentiment TEXT,
    ADD COLUMN IF NOT EXISTS raw JSONB NOT NULL DEFAULT '{}'::jsonb,
    ADD COLUMN IF NOT EXISTS last_seen_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    ADD COLUMN IF NOT EXISTS updated_at TIMESTAMPTZ NOT NULL DEFAULT now();

CREATE UNIQUE INDEX IF NOT EXISTS idx_company_tickets_external
    ON company_tickets(company_id, source_id, external_id)
    WHERE external_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_company_tickets_company
    ON company_tickets(company_id, updated_at DESC);

CREATE INDEX IF NOT EXISTS idx_company_tickets_status_priority
    ON company_tickets(company_id, status, priority);

CREATE TABLE IF NOT EXISTS company_invoices (
    id                   UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id           UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    source_id            UUID REFERENCES company_business_sources(id) ON DELETE SET NULL,
    external_id          TEXT,
    customer_external_id TEXT,
    status               TEXT,
    total_amount         DOUBLE PRECISION,
    currency             TEXT NOT NULL DEFAULT 'USD',
    raw                  JSONB NOT NULL DEFAULT '{}'::jsonb,
    last_seen_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at           TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at           TIMESTAMPTZ NOT NULL DEFAULT now()
);

ALTER TABLE company_invoices
    ADD COLUMN IF NOT EXISTS source_id UUID REFERENCES company_business_sources(id) ON DELETE SET NULL,
    ADD COLUMN IF NOT EXISTS external_id TEXT,
    ADD COLUMN IF NOT EXISTS customer_external_id TEXT,
    ADD COLUMN IF NOT EXISTS status TEXT,
    ADD COLUMN IF NOT EXISTS total_amount DOUBLE PRECISION,
    ADD COLUMN IF NOT EXISTS currency TEXT NOT NULL DEFAULT 'USD',
    ADD COLUMN IF NOT EXISTS raw JSONB NOT NULL DEFAULT '{}'::jsonb,
    ADD COLUMN IF NOT EXISTS last_seen_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    ADD COLUMN IF NOT EXISTS updated_at TIMESTAMPTZ NOT NULL DEFAULT now();

CREATE UNIQUE INDEX IF NOT EXISTS idx_company_invoices_external
    ON company_invoices(company_id, source_id, external_id)
    WHERE external_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_company_invoices_company
    ON company_invoices(company_id, updated_at DESC);

CREATE INDEX IF NOT EXISTS idx_company_invoices_status
    ON company_invoices(company_id, status);

CREATE TABLE IF NOT EXISTS company_business_definitions (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    term_key            TEXT NOT NULL,
    title               TEXT NOT NULL,
    definition          TEXT NOT NULL,
    owner               TEXT,
    source              TEXT NOT NULL DEFAULT 'operator',
    tags                JSONB NOT NULL DEFAULT '[]'::jsonb,
    status              TEXT NOT NULL DEFAULT 'draft',
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (status IN ('draft','active','needs_review','archived'))
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_company_business_definitions_key
    ON company_business_definitions(company_id, term_key);

CREATE TABLE IF NOT EXISTS company_data_quality_checks (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    entity_kind         TEXT NOT NULL,
    check_key           TEXT NOT NULL,
    title               TEXT NOT NULL,
    severity            TEXT NOT NULL DEFAULT 'medium',
    status              TEXT NOT NULL DEFAULT 'unknown',
    result              JSONB NOT NULL DEFAULT '{}'::jsonb,
    last_run_at         TIMESTAMPTZ,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (severity IN ('low','medium','high','critical')),
    CHECK (status IN ('unknown','pass','warn','fail'))
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_company_data_quality_checks_key
    ON company_data_quality_checks(company_id, entity_kind, check_key);

CREATE TABLE IF NOT EXISTS company_analytics_store_configs (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    engine              TEXT NOT NULL DEFAULT 'postgres',
    status              TEXT NOT NULL DEFAULT 'planned',
    connection_ref      TEXT,
    config              JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (engine IN ('postgres','duckdb','clickhouse','warehouse')),
    CHECK (status IN ('planned','configured','healthy','degraded','disabled'))
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_company_analytics_store_configs_engine
    ON company_analytics_store_configs(company_id, engine);

CREATE TABLE IF NOT EXISTS company_analytics_signals (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    signal_kind         TEXT NOT NULL,
    entity_kind         TEXT NOT NULL,
    metric_key          TEXT NOT NULL,
    value               DOUBLE PRECISION,
    confidence          DOUBLE PRECISION NOT NULL DEFAULT 0.65,
    window_start        TIMESTAMPTZ,
    window_end          TIMESTAMPTZ,
    payload             JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (signal_kind IN ('forecast','anomaly','optimization')),
    CHECK (confidence >= 0 AND confidence <= 1)
);

CREATE INDEX IF NOT EXISTS idx_company_analytics_signals_company
    ON company_analytics_signals(company_id, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_company_analytics_signals_kind
    ON company_analytics_signals(company_id, signal_kind, created_at DESC);
