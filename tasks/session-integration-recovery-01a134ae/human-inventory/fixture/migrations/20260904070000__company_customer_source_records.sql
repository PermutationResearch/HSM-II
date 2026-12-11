-- Split the fused customer identity.
--
-- 20260610120000__customer_intake.sql created company_customers as the governed
-- customer profile, keyed by (company_id, external_ref).  20260706124500__
-- company_business_data_layer.sql then layered a per-source connector mirror onto
-- the same table, keyed by (company_id, source_id, external_id).  Its CREATE TABLE
-- IF NOT EXISTS was a no-op against the existing table, so only its ALTERs applied
-- and both identities came to share one table behind two disjoint partial unique
-- indexes.  Neither index constrained the other, so one real customer could occupy
-- two rows; and because company_invoices, company_orders and company_tickets carry
-- customer_external_id in the connector namespace, the governed row was unreachable
-- from its own business facts.
--
-- After this migration:
--   company_customers                = canonical entity,  (company_id, external_ref)
--   company_customer_source_records  = per-source mirror, (company_id, source_id, external_id)
--                                      with a foreign key to the canonical row.

CREATE TABLE IF NOT EXISTS company_customer_source_records (
    id             UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id     UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    customer_id    UUID NOT NULL REFERENCES company_customers(id) ON DELETE CASCADE,
    source_id      UUID NOT NULL REFERENCES company_business_sources(id) ON DELETE CASCADE,
    external_id    TEXT NOT NULL,
    name           TEXT,
    email          TEXT,
    segment        TEXT,
    status         TEXT,
    lifetime_value DOUBLE PRECISION,
    raw            JSONB NOT NULL DEFAULT '{}'::jsonb,
    last_seen_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at     TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE UNIQUE INDEX IF NOT EXISTS uq_company_customer_source_records_identity
    ON company_customer_source_records(company_id, source_id, external_id);

CREATE INDEX IF NOT EXISTS idx_company_customer_source_records_customer
    ON company_customer_source_records(customer_id);

CREATE INDEX IF NOT EXISTS idx_company_customer_source_records_external
    ON company_customer_source_records(company_id, external_id);

-- Move existing connector-shaped rows into the mirror.  Each such row remains its
-- own canonical customer: two rows describing one real customer cannot be merged
-- automatically, because nothing in the schema ever recorded that they were the
-- same entity.  Merging stays an explicit, receipted decision.
INSERT INTO company_customer_source_records
    (company_id, customer_id, source_id, external_id, name, email, segment, status,
     lifetime_value, raw, last_seen_at)
SELECT c.company_id,
       c.id,
       c.source_id,
       c.external_id,
       c.name,
       c.email,
       c.segment,
       c.status,
       c.lifetime_value,
       COALESCE(c.raw, '{}'::jsonb),
       COALESCE(c.last_seen_at, now())
FROM company_customers c
WHERE c.external_id IS NOT NULL
  AND c.source_id IS NOT NULL
ON CONFLICT (company_id, source_id, external_id) DO NOTHING;

-- Give connector-created rows a canonical identity so every customer is addressable
-- by external_ref.  Only the first candidate per (company_id, external_id) takes the
-- ref; any others keep NULL rather than violate the canonical key.
WITH ranked AS (
    SELECT c.id,
           c.company_id,
           c.external_id,
           row_number() OVER (
               PARTITION BY c.company_id, c.external_id
               ORDER BY c.created_at, c.id
           ) AS rn
    FROM company_customers c
    WHERE c.external_ref IS NULL
      AND c.external_id IS NOT NULL
)
UPDATE company_customers c
SET external_ref = ranked.external_id,
    updated_at = now()
FROM ranked
WHERE c.id = ranked.id
  AND ranked.rn = 1
  AND NOT EXISTS (
      SELECT 1
      FROM company_customers other
      WHERE other.company_id = ranked.company_id
        AND other.external_ref = ranked.external_id
  );

-- (company_id, source_id, external_id) is no longer an identity on the canonical
-- table; it belongs to the mirror.  company_customers.external_id and .source_id
-- are retained as the primary-source denormalization for display and back-compat.
DROP INDEX IF EXISTS idx_company_customers_external;
