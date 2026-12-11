-- Plane-parity customer intake: customer profiles and customer requests that can
-- be promoted into Company OS tasks/work items without creating a second ledger.

CREATE TABLE IF NOT EXISTS company_customers (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id      UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    external_ref    TEXT,
    name            TEXT NOT NULL,
    email           TEXT,
    organization    TEXT,
    segment         TEXT,
    status          TEXT NOT NULL DEFAULT 'active',
    properties      JSONB NOT NULL DEFAULT '{}',
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_customers_status_chk CHECK (
        status IN ('active', 'prospect', 'churned', 'archived')
    )
);

CREATE UNIQUE INDEX IF NOT EXISTS uq_company_customers_external_ref
    ON company_customers(company_id, external_ref)
    WHERE external_ref IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_company_customers_company
    ON company_customers(company_id, updated_at DESC);
CREATE INDEX IF NOT EXISTS idx_company_customers_email
    ON company_customers(company_id, lower(email))
    WHERE email IS NOT NULL;

CREATE TABLE IF NOT EXISTS customer_requests (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    customer_id         UUID REFERENCES company_customers(id) ON DELETE SET NULL,
    task_id             UUID REFERENCES tasks(id) ON DELETE SET NULL,
    source              TEXT NOT NULL DEFAULT 'manual',
    source_ref          TEXT,
    title               TEXT NOT NULL,
    body                TEXT,
    request_type        TEXT NOT NULL DEFAULT 'feedback',
    status              TEXT NOT NULL DEFAULT 'new',
    priority            INT NOT NULL DEFAULT 0,
    evidence            JSONB NOT NULL DEFAULT '{}',
    intake_meta         JSONB NOT NULL DEFAULT '{}',
    created_by          TEXT,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT customer_requests_type_chk CHECK (
        request_type IN ('bug', 'feature', 'feedback', 'support', 'sales', 'risk', 'other')
    ),
    CONSTRAINT customer_requests_status_chk CHECK (
        status IN ('new', 'triaged', 'linked', 'closed', 'rejected')
    )
);

CREATE UNIQUE INDEX IF NOT EXISTS uq_customer_requests_source_ref
    ON customer_requests(company_id, source, source_ref)
    WHERE source_ref IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_customer_requests_company_status
    ON customer_requests(company_id, status, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_customer_requests_customer
    ON customer_requests(customer_id, created_at DESC)
    WHERE customer_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_customer_requests_task
    ON customer_requests(task_id)
    WHERE task_id IS NOT NULL;
