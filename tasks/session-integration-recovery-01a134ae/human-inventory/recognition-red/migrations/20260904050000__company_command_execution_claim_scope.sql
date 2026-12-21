-- Scope keyed command claims by tenant.
--
-- The original command ledger primary key omitted company_id. That made a
-- caller-supplied key global to every company and allowed a same-input retry
-- in one company to replay another company's receipt. Preserve the nullable
-- scope used by local compatibility commands while making tenant claims
-- independent.

ALTER TABLE public.company_command_execution_claims
    DROP CONSTRAINT IF EXISTS company_command_execution_claims_pkey;

ALTER TABLE public.company_command_execution_claims
    ADD CONSTRAINT company_command_execution_claims_pkey PRIMARY KEY (execution_id);

CREATE UNIQUE INDEX IF NOT EXISTS company_command_execution_claims_tenant_key_idx
    ON public.company_command_execution_claims
       (company_id, command_id, command_version, idempotency_key_digest)
    WHERE company_id IS NOT NULL;

CREATE UNIQUE INDEX IF NOT EXISTS company_command_execution_claims_local_key_idx
    ON public.company_command_execution_claims
       (command_id, command_version, idempotency_key_digest)
    WHERE company_id IS NULL;

COMMENT ON TABLE public.company_command_execution_claims IS
    'Atomic keyed-idempotency claims scoped by company (or by the null local scope) before a typed command runs.';
