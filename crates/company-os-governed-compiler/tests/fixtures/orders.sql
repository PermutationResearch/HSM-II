-- Disposable compiler fixture. Values below are intentionally hand-checkable.
-- The application stores source order amounts as double precision; this fixture
-- retains that type so missing/nonfinite source values exercise real behavior.
DROP SCHEMA public CASCADE;
CREATE SCHEMA public;

CREATE FUNCTION app_current_company_id() RETURNS uuid LANGUAGE sql STABLE AS $$
    SELECT nullif(current_setting('app.current_company_id', true), '')::uuid
$$;

CREATE TABLE companies (id uuid PRIMARY KEY);

CREATE TABLE company_business_sources (
    id uuid PRIMARY KEY,
    company_id uuid NOT NULL,
    name text NOT NULL DEFAULT 'compiler fixture',
    source_kind text NOT NULL DEFAULT 'orders',
    status text NOT NULL DEFAULT 'healthy'
);

CREATE TABLE company_customers (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id uuid NOT NULL,
    source_id uuid REFERENCES company_business_sources(id),
    external_id text,
    external_ref text,
    name text NOT NULL DEFAULT 'fixture customer',
    email text,
    segment text,
    status text,
    lifetime_value double precision,
    raw jsonb NOT NULL DEFAULT '{}'::jsonb,
    last_seen_at timestamptz NOT NULL DEFAULT '2026-11-15T00:00:00Z',
    created_at timestamptz NOT NULL DEFAULT '2026-11-01T00:00:00Z',
    updated_at timestamptz NOT NULL DEFAULT '2026-11-15T00:00:00Z'
);
CREATE UNIQUE INDEX idx_company_customers_external
    ON company_customers(company_id, source_id, external_id)
    WHERE external_id IS NOT NULL;
CREATE UNIQUE INDEX idx_company_customers_external_ref
    ON company_customers(company_id, external_ref)
    WHERE external_ref IS NOT NULL;

-- setUp applies the actual 20260904070000 migration after this fixture.
-- That migration creates/backfills company_customer_source_records and drops
-- idx_company_customers_external; these compatibility fields are primary-source
-- display data, not the source identity used by the compiler.

CREATE TABLE company_orders (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id uuid NOT NULL,
    source_id uuid REFERENCES company_business_sources(id),
    external_id text,
    customer_external_id text,
    status text,
    total_amount double precision,
    currency text NOT NULL DEFAULT 'USD',
    last_seen_at timestamptz NOT NULL DEFAULT '2026-11-15T00:00:00Z',
    created_at timestamptz NOT NULL,
    updated_at timestamptz NOT NULL DEFAULT '2026-11-15T00:00:00Z'
);
CREATE UNIQUE INDEX idx_company_orders_external
    ON company_orders(company_id, source_id, external_id)
    WHERE external_id IS NOT NULL;

INSERT INTO companies(id) VALUES
    ('10000000-0000-0000-0000-000000000001'),
    ('10000000-0000-0000-0000-000000000002');

INSERT INTO company_business_sources(id, company_id) VALUES
    ('20000000-0000-0000-0000-000000000001', '10000000-0000-0000-0000-000000000001'),
    ('20000000-0000-0000-0000-000000000002', '10000000-0000-0000-0000-000000000001'),
    ('20000000-0000-0000-0000-000000000003', '10000000-0000-0000-0000-000000000002');

INSERT INTO company_customers(company_id, source_id, external_id, segment) VALUES
    ('10000000-0000-0000-0000-000000000001', '20000000-0000-0000-0000-000000000001', 'alpha', 'premium'),
    ('10000000-0000-0000-0000-000000000001', '20000000-0000-0000-0000-000000000001', 'beta', 'standard'),
    ('10000000-0000-0000-0000-000000000001', '20000000-0000-0000-0000-000000000002', 'alpha', 'other-source'),
    ('10000000-0000-0000-0000-000000000002', '20000000-0000-0000-0000-000000000003', 'alpha', 'other-tenant');

-- Five in-period USD orders for company A/source A: count 5, total 100,
-- mean 20. Premium: count 2,total 30,mean 15. Standard: count 1,total 30,
-- mean 30. Missing customer: count 2,total 40,mean 20.
INSERT INTO company_orders
    (company_id, source_id, external_id, customer_external_id, status, total_amount, currency, created_at)
VALUES
    ('10000000-0000-0000-0000-000000000001', '20000000-0000-0000-0000-000000000001', 'ord-100', 'alpha', 'paid', 10, 'USD', '2026-11-01T00:00:00Z'),
    ('10000000-0000-0000-0000-000000000001', '20000000-0000-0000-0000-000000000001', 'ord-101', 'alpha', 'paid', 20, 'USD', '2026-11-01T12:00:00Z'),
    ('10000000-0000-0000-0000-000000000001', '20000000-0000-0000-0000-000000000001', 'ord-102', 'beta', 'pending', 30, 'USD', '2026-11-02T00:00:00Z'),
    ('10000000-0000-0000-0000-000000000001', '20000000-0000-0000-0000-000000000001', 'ord-103', 'missing', 'paid', 40, 'USD', '2026-11-03T00:00:00Z'),
    ('10000000-0000-0000-0000-000000000001', '20000000-0000-0000-0000-000000000001', 'ord-104', NULL, 'pending', 0, 'USD', '2026-11-04T00:00:00Z'),
    ('10000000-0000-0000-0000-000000000001', '20000000-0000-0000-0000-000000000001', 'ord-cad', 'alpha', 'paid', 1000, 'CAD', '2026-11-01T00:00:00Z'),
    ('10000000-0000-0000-0000-000000000001', '20000000-0000-0000-0000-000000000001', 'ord-before', 'alpha', 'paid', 500, 'USD', '2026-10-31T23:59:59Z'),
    ('10000000-0000-0000-0000-000000000001', '20000000-0000-0000-0000-000000000001', 'ord-end', 'alpha', 'paid', 600, 'USD', '2026-12-01T00:00:00Z'),
    ('10000000-0000-0000-0000-000000000001', '20000000-0000-0000-0000-000000000002', 'ord-100', 'alpha', 'paid', 700, 'USD', '2026-11-01T00:00:00Z'),
    ('10000000-0000-0000-0000-000000000002', '20000000-0000-0000-0000-000000000003', 'ord-100', 'alpha', 'paid', 800, 'USD', '2026-11-01T00:00:00Z');
