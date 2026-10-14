-- Company OS command execution ledger.
--
-- The typed command runner (crates/company-os-command-runner) records one
-- receipt per governed operational command and claims keyed idempotency
-- atomically before the typed target runs. Approval-gated operations consume a
-- one-shot row from the existing company_approval_requests ledger; this
-- migration deliberately adds no second approvals table.
--
-- company_id is nullable: local compatibility wrappers (for example
-- `scripts/company-os-pack validate`) execute without a tenant. Rows carrying a
-- company are tenant-owned and cascade with the company.

CREATE TABLE IF NOT EXISTS public.company_command_execution_claims (
    command_id             TEXT        NOT NULL,
    command_version        TEXT        NOT NULL,
    idempotency_key_digest TEXT        NOT NULL,
    input_digest           TEXT        NOT NULL,
    execution_id           UUID        NOT NULL UNIQUE,
    company_id             UUID        REFERENCES public.companies(id) ON DELETE CASCADE,
    claimed_at             TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (command_id, command_version, idempotency_key_digest),
    CONSTRAINT company_command_execution_claims_key_digest_check
        CHECK (idempotency_key_digest ~ '^sha256:[0-9a-f]{64}$'),
    CONSTRAINT company_command_execution_claims_input_digest_check
        CHECK (input_digest ~ '^sha256:[0-9a-f]{64}$')
);

CREATE TABLE IF NOT EXISTS public.company_command_execution_receipts (
    execution_id           UUID        PRIMARY KEY,
    company_id             UUID        REFERENCES public.companies(id) ON DELETE CASCADE,
    command_id             TEXT        NOT NULL,
    command_version        TEXT        NOT NULL,
    legacy_path            TEXT        NOT NULL,
    task_id                UUID,
    run_id                 UUID,
    surface                TEXT        NOT NULL,
    authority              TEXT        NOT NULL,
    input_digest           TEXT        NOT NULL,
    idempotency_key_digest TEXT,
    approval_id            UUID        REFERENCES public.company_approval_requests(id) ON DELETE SET NULL,
    started_at             TIMESTAMPTZ NOT NULL,
    duration_ms            BIGINT      NOT NULL,
    attempts               INTEGER     NOT NULL,
    status                 TEXT        NOT NULL,
    exit_status            INTEGER,
    result_digest          TEXT,
    error                  TEXT,
    receipt                JSONB       NOT NULL,
    recorded_at            TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_command_execution_receipts_status_check
        CHECK (status IN ('succeeded','failed','timed_out','cancelled',
                          'reconciliation_required','refused','replayed')),
    CONSTRAINT company_command_execution_receipts_input_digest_check
        CHECK (input_digest ~ '^sha256:[0-9a-f]{64}$'),
    CONSTRAINT company_command_execution_receipts_document_check
        CHECK (jsonb_typeof(receipt) = 'object'
               AND receipt->>'schema' = 'hsm.company_os.command_execution_receipt.v1'
               AND (receipt->>'execution_id')::uuid = execution_id)
);

CREATE INDEX IF NOT EXISTS company_command_execution_receipts_command_idx
    ON public.company_command_execution_receipts (command_id, command_version, started_at DESC);
CREATE INDEX IF NOT EXISTS company_command_execution_receipts_legacy_path_idx
    ON public.company_command_execution_receipts (legacy_path, started_at DESC);
CREATE INDEX IF NOT EXISTS company_command_execution_receipts_run_idx
    ON public.company_command_execution_receipts (run_id)
    WHERE run_id IS NOT NULL;

-- A one-shot approval admits at most one execution.
CREATE UNIQUE INDEX IF NOT EXISTS company_command_execution_receipts_approval_idx
    ON public.company_command_execution_receipts (approval_id)
    WHERE approval_id IS NOT NULL;

CREATE OR REPLACE FUNCTION public.company_command_execution_receipts_immutable_guard()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE'
       AND OLD.company_id IS NOT NULL
       AND NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'company_command_execution_receipts is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

DROP TRIGGER IF EXISTS company_command_execution_receipts_immutable_trg
    ON public.company_command_execution_receipts;
CREATE TRIGGER company_command_execution_receipts_immutable_trg
    BEFORE UPDATE OR DELETE ON public.company_command_execution_receipts
    FOR EACH ROW EXECUTE FUNCTION public.company_command_execution_receipts_immutable_guard();

-- Claims are also immutable once taken: a claim is released only by the
-- company cascade. Re-running a keyed command with a completed receipt replays;
-- a claim without a receipt requires reconciliation, never a silent retry.
CREATE OR REPLACE FUNCTION public.company_command_execution_claims_immutable_guard()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE'
       AND OLD.company_id IS NOT NULL
       AND NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'company_command_execution_claims is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

DROP TRIGGER IF EXISTS company_command_execution_claims_immutable_trg
    ON public.company_command_execution_claims;
CREATE TRIGGER company_command_execution_claims_immutable_trg
    BEFORE UPDATE OR DELETE ON public.company_command_execution_claims
    FOR EACH ROW EXECUTE FUNCTION public.company_command_execution_claims_immutable_guard();

REVOKE ALL ON public.company_command_execution_claims,
              public.company_command_execution_receipts FROM PUBLIC;
DO $do$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT ON public.company_command_execution_claims TO hsm_company_runtime;
        GRANT SELECT, INSERT ON public.company_command_execution_receipts TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_command_execution_claims TO hsm_company_readonly;
        GRANT SELECT ON public.company_command_execution_receipts TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT ALL ON public.company_command_execution_claims,
                     public.company_command_execution_receipts TO hsm_admin;
    END IF;
END
$do$;

COMMENT ON TABLE public.company_command_execution_claims IS
    'Atomic keyed-idempotency claims taken by the typed command runner before a target executes.';
COMMENT ON TABLE public.company_command_execution_receipts IS
    'Append-only hsm.company_os.command_execution_receipt.v1 documents for governed operational commands.';
