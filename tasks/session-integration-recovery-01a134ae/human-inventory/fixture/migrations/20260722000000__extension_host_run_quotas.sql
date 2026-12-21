-- Durable, run-scoped extension host quotas (Phase E, Task 17).
--
-- A trusted extension receives no ambient host authority. Each run/capability
-- budget is explicitly configured for the extension's current generation and
-- consumed atomically at the hostcall boundary. Trust transitions invalidate
-- old rows because every lookup includes generation_epoch.

CREATE UNIQUE INDEX IF NOT EXISTS uq_company_extensions_id_company
    ON company_extensions (id, company_id);

CREATE UNIQUE INDEX IF NOT EXISTS uq_agent_runs_id_company
    ON agent_runs (id, company_id);

CREATE TABLE IF NOT EXISTS company_extension_host_run_quotas (
    company_id         UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    extension_row_id   UUID NOT NULL,
    generation_epoch   BIGINT NOT NULL,
    run_id             UUID NOT NULL,
    capability         TEXT NOT NULL,
    configured_limit   BIGINT NOT NULL,
    remaining          BIGINT NOT NULL,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, extension_row_id, generation_epoch, run_id, capability),
    CONSTRAINT company_extension_host_run_quotas_capability_chk
        CHECK (btrim(capability) <> ''),
    CONSTRAINT company_extension_host_run_quotas_bounds_chk
        CHECK (configured_limit >= 0 AND remaining >= 0 AND remaining <= configured_limit),
    CONSTRAINT company_extension_host_run_quotas_extension_tenant_fk
        FOREIGN KEY (extension_row_id, company_id)
        REFERENCES company_extensions(id, company_id) ON DELETE CASCADE,
    CONSTRAINT company_extension_host_run_quotas_run_tenant_fk
        FOREIGN KEY (run_id, company_id)
        REFERENCES agent_runs(id, company_id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_company_extension_host_run_quotas_run
    ON company_extension_host_run_quotas (company_id, run_id, extension_row_id);
