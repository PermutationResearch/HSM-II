-- Durable prepare/commit/verify ledger for irreversible universal-extension
-- effects. Domain-specific outboxes remain untouched: this ledger is keyed by
-- the universal extension identity/capability contract and is the primary
-- authority for unknown external outcomes.

CREATE TABLE IF NOT EXISTS company_extension_effect_operations (
    operation_id       UUID PRIMARY KEY,
    company_id         UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    extension_row_id   UUID NOT NULL,
    extension_id       TEXT NOT NULL,
    extension_version  TEXT NOT NULL,
    principal_id       UUID NOT NULL,
    task_id            UUID,
    run_id             UUID,
    invocation_id      UUID NOT NULL,
    capability         TEXT NOT NULL,
    effect             TEXT NOT NULL,
    resource_scope     JSONB NOT NULL,
    idempotency_key    TEXT NOT NULL,
    input_digest       TEXT NOT NULL,
    state              TEXT NOT NULL DEFAULT 'prepared',
    state_version      BIGINT NOT NULL DEFAULT 1,
    prepared_effect    JSONB NOT NULL DEFAULT '{}'::jsonb,
    external_reference TEXT,
    verification       JSONB NOT NULL DEFAULT '{}'::jsonb,
    failure            JSONB NOT NULL DEFAULT '{}'::jsonb,
    latest_receipt_id  UUID NOT NULL,
    prepared_at        TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    committed_at       TIMESTAMPTZ,
    terminal_at        TIMESTAMPTZ,
    updated_at         TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_extension_effect_operation_extension_fk
        FOREIGN KEY (extension_row_id, company_id)
        REFERENCES company_extensions(id, company_id) ON DELETE RESTRICT,
    CONSTRAINT company_extension_effect_operation_task_fk
        FOREIGN KEY (company_id, task_id)
        REFERENCES tasks(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_extension_effect_operation_run_fk
        FOREIGN KEY (company_id, run_id)
        REFERENCES agent_runs_stored(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_extension_effect_operation_receipt_fk
        FOREIGN KEY (company_id, latest_receipt_id)
        REFERENCES governance_events_stored(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_extension_effect_operation_identity_chk CHECK (
        btrim(extension_id) <> ''
        AND btrim(extension_version) <> ''
        AND capability ~ '^[A-Za-z0-9][A-Za-z0-9._:/-]*$'
        AND char_length(idempotency_key) BETWEEN 1 AND 256
        AND input_digest ~ '^sha256:[A-Fa-f0-9]{64}$'
        AND (external_reference IS NULL
             OR char_length(btrim(external_reference)) BETWEEN 1 AND 1024)
    ),
    CONSTRAINT company_extension_effect_operation_effect_chk CHECK (
        effect IN (
            'external_mutation', 'financial_effect', 'communication_effect',
            'identity_or_permission_change', 'destructive_effect'
        )
    ),
    CONSTRAINT company_extension_effect_operation_state_chk CHECK (
        state IN (
            'prepared', 'committed', 'verified',
            'reconciliation_required', 'failed'
        )
    ),
    CONSTRAINT company_extension_effect_operation_json_chk CHECK (
        jsonb_typeof(prepared_effect) = 'object'
        AND jsonb_typeof(verification) = 'object'
        AND jsonb_typeof(failure) = 'object'
        AND jsonb_typeof(resource_scope) = 'object'
        AND company_extension_token_grants_valid(
            jsonb_build_array(jsonb_build_object(
                'capability', capability,
                'effect', effect,
                'resources', jsonb_build_array(resource_scope)
            ))
        )
    ),
    CONSTRAINT company_extension_effect_operation_version_chk
        CHECK (state_version >= 1),
    CONSTRAINT company_extension_effect_operation_state_shape_chk CHECK (
        (state = 'prepared'
            AND external_reference IS NULL
            AND verification = '{}'::jsonb
            AND failure = '{}'::jsonb
            AND committed_at IS NULL
            AND terminal_at IS NULL)
        OR (state = 'committed'
            AND btrim(external_reference) <> ''
            AND verification = '{}'::jsonb
            AND failure = '{}'::jsonb
            AND committed_at IS NOT NULL
            AND terminal_at IS NULL)
        OR (state = 'verified'
            AND btrim(external_reference) <> ''
            AND committed_at IS NOT NULL
            AND terminal_at IS NOT NULL
            AND verification <> '{}'::jsonb
            AND failure = '{}'::jsonb)
        OR (state = 'reconciliation_required'
            AND terminal_at IS NULL)
        OR (state = 'failed'
            AND terminal_at IS NOT NULL
            AND verification = '{}'::jsonb
            AND failure <> '{}'::jsonb)
    ),
    CONSTRAINT uq_company_extension_effect_idempotency
        UNIQUE (company_id, extension_id, idempotency_key),
    CONSTRAINT uq_company_extension_effect_operation_company
        UNIQUE (company_id, operation_id)
);

CREATE INDEX IF NOT EXISTS idx_company_extension_effect_reconciliation
    ON company_extension_effect_operations (company_id, state, updated_at)
    WHERE state = 'reconciliation_required';

CREATE OR REPLACE FUNCTION company_extension_effect_operation_guard()
RETURNS TRIGGER
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
DECLARE
    expected_action TEXT;
BEGIN
    IF TG_OP = 'DELETE' THEN
        RAISE EXCEPTION 'extension effect operations cannot be deleted';
    ELSIF TG_OP = 'INSERT' THEN
        IF NEW.state <> 'prepared' OR NEW.state_version <> 1 THEN
            RAISE EXCEPTION 'extension effect operation must begin prepared at version 1';
        END IF;
    ELSE
        IF ROW(
            NEW.operation_id, NEW.company_id, NEW.extension_row_id,
            NEW.extension_id, NEW.extension_version, NEW.principal_id,
            NEW.task_id, NEW.run_id, NEW.invocation_id, NEW.capability,
            NEW.effect, NEW.idempotency_key, NEW.input_digest,
            NEW.resource_scope, NEW.prepared_effect, NEW.prepared_at
        ) IS DISTINCT FROM ROW(
            OLD.operation_id, OLD.company_id, OLD.extension_row_id,
            OLD.extension_id, OLD.extension_version, OLD.principal_id,
            OLD.task_id, OLD.run_id, OLD.invocation_id, OLD.capability,
            OLD.effect, OLD.idempotency_key, OLD.input_digest,
            OLD.resource_scope, OLD.prepared_effect, OLD.prepared_at
        ) THEN
            RAISE EXCEPTION 'extension effect operation identity is immutable';
        END IF;
        IF NEW.state_version <> OLD.state_version + 1 THEN
            RAISE EXCEPTION 'extension effect state version must advance exactly once';
        END IF;
        IF NEW.latest_receipt_id = OLD.latest_receipt_id THEN
            RAISE EXCEPTION 'extension effect transition requires a new receipt';
        END IF;
        IF NOT (
            (OLD.state = 'prepared' AND NEW.state IN (
                'committed', 'reconciliation_required', 'failed'))
            OR (OLD.state = 'committed' AND NEW.state IN (
                'verified', 'reconciliation_required', 'failed'))
            OR (OLD.state = 'reconciliation_required' AND NEW.state IN (
                'committed', 'verified', 'failed'))
        ) THEN
            RAISE EXCEPTION 'invalid extension effect transition % -> %',
                OLD.state, NEW.state;
        END IF;
    END IF;

    expected_action := CASE NEW.state
        WHEN 'prepared' THEN 'authored_extension_effect_prepared'
        WHEN 'committed' THEN 'authored_extension_effect_committed'
        WHEN 'verified' THEN 'authored_extension_effect_verified'
        WHEN 'reconciliation_required' THEN
            'authored_extension_effect_reconciliation_required'
        WHEN 'failed' THEN 'authored_extension_effect_failed'
    END;
    IF NOT EXISTS (
        SELECT 1
          FROM public.governance_events_stored receipt
         WHERE receipt.id = NEW.latest_receipt_id
           AND receipt.company_id = NEW.company_id
           AND receipt.actor = 'extension_host'
           AND receipt.origin = 'system'
           AND receipt.action = expected_action
           AND receipt.subject_type = 'company_extension_effect'
           AND receipt.subject_id = NEW.operation_id::text
           AND receipt.payload ->> 'operation_id' = NEW.operation_id::text
           AND receipt.payload ->> 'extension_id' = NEW.extension_id
           AND receipt.payload ->> 'extension_version' = NEW.extension_version
           AND receipt.payload ->> 'state' = NEW.state
           AND receipt.payload ->> 'capability' = NEW.capability
           AND receipt.payload ->> 'effect' = NEW.effect
           AND receipt.payload ->> 'state_version' = NEW.state_version::text
           AND receipt.payload ->> 'input_digest' = NEW.input_digest
    ) THEN
        RAISE EXCEPTION 'extension effect transition requires its matching system receipt';
    END IF;
    RETURN NEW;
END;
$$;

DROP TRIGGER IF EXISTS trg_company_extension_effect_operation_guard
    ON company_extension_effect_operations;
CREATE TRIGGER trg_company_extension_effect_operation_guard
    BEFORE INSERT OR UPDATE OR DELETE ON company_extension_effect_operations
    FOR EACH ROW EXECUTE FUNCTION company_extension_effect_operation_guard();

CREATE TABLE IF NOT EXISTS company_extension_effect_events (
    event_id       UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id     UUID NOT NULL,
    operation_id   UUID NOT NULL,
    sequence       BIGINT NOT NULL,
    state          TEXT NOT NULL,
    effect_envelope JSONB NOT NULL,
    receipt_id     UUID NOT NULL,
    created_at     TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_extension_effect_event_operation_fk
        FOREIGN KEY (company_id, operation_id)
        REFERENCES company_extension_effect_operations(company_id, operation_id)
        ON DELETE RESTRICT,
    CONSTRAINT company_extension_effect_event_receipt_fk
        FOREIGN KEY (company_id, receipt_id)
        REFERENCES governance_events_stored(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_extension_effect_event_sequence_chk CHECK (sequence >= 1),
    CONSTRAINT company_extension_effect_event_state_chk CHECK (
        state IN (
            'prepared', 'committed', 'verified',
            'reconciliation_required', 'failed'
        )
    ),
    CONSTRAINT company_extension_effect_event_envelope_chk CHECK (
        jsonb_typeof(effect_envelope) = 'object'
    ),
    CONSTRAINT uq_company_extension_effect_event_sequence
        UNIQUE (company_id, operation_id, sequence)
);

CREATE OR REPLACE FUNCTION company_extension_effect_event_guard()
RETURNS TRIGGER
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP <> 'INSERT' THEN
        RAISE EXCEPTION 'extension effect events are append-only';
    END IF;
    IF NOT EXISTS (
        SELECT 1
          FROM public.company_extension_effect_operations operation
         WHERE operation.company_id = NEW.company_id
           AND operation.operation_id = NEW.operation_id
           AND operation.state_version = NEW.sequence
           AND operation.state = NEW.state
           AND operation.latest_receipt_id = NEW.receipt_id
           AND NEW.effect_envelope ->> 'operationId' = operation.operation_id::text
           AND NEW.effect_envelope ->> 'extensionId' = operation.extension_id
           AND NEW.effect_envelope ->> 'extensionVersion' = operation.extension_version
           AND NEW.effect_envelope ->> 'capability' = operation.capability
           AND NEW.effect_envelope ->> 'effect' = operation.effect
           AND NEW.effect_envelope ->> 'state' = operation.state
           AND NEW.effect_envelope ->> 'inputDigest' = operation.input_digest
           AND NEW.effect_envelope -> 'resource' = operation.resource_scope
    ) THEN
        RAISE EXCEPTION 'extension effect event must match the current operation transition';
    END IF;
    RETURN NEW;
END;
$$;

DROP TRIGGER IF EXISTS trg_company_extension_effect_event_guard
    ON company_extension_effect_events;
CREATE TRIGGER trg_company_extension_effect_event_guard
    BEFORE INSERT OR UPDATE OR DELETE ON company_extension_effect_events
    FOR EACH ROW EXECUTE FUNCTION company_extension_effect_event_guard();

-- The row and its append-only event are written in one transaction. This
-- deferred constraint prevents a caller from committing an operation version
-- without its matching history event. The event guard requires the operation
-- transition to be visible first; this check closes the converse invariant at
-- commit time.
CREATE OR REPLACE FUNCTION company_extension_effect_operation_requires_event()
RETURNS TRIGGER
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF NOT EXISTS (
        SELECT 1
          FROM public.company_extension_effect_events event
         WHERE event.company_id = NEW.company_id
           AND event.operation_id = NEW.operation_id
           AND event.sequence = NEW.state_version
           AND event.state = NEW.state
           AND event.receipt_id = NEW.latest_receipt_id
    ) THEN
        RAISE EXCEPTION 'extension effect operation transition requires its matching event';
    END IF;
    RETURN NEW;
END;
$$;

DROP TRIGGER IF EXISTS trg_company_extension_effect_operation_requires_event
    ON company_extension_effect_operations;
CREATE CONSTRAINT TRIGGER trg_company_extension_effect_operation_requires_event
    AFTER INSERT OR UPDATE ON company_extension_effect_operations
    DEFERRABLE INITIALLY DEFERRED
    FOR EACH ROW EXECUTE FUNCTION company_extension_effect_operation_requires_event();

REVOKE ALL ON company_extension_effect_operations,
    company_extension_effect_events FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON company_extension_effect_operations
    TO hsm_company_runtime;
GRANT SELECT, INSERT ON company_extension_effect_events TO hsm_company_runtime;
GRANT ALL ON company_extension_effect_operations,
    company_extension_effect_events TO hsm_admin;
REVOKE ALL ON FUNCTION company_extension_effect_operation_guard(),
    company_extension_effect_event_guard(),
    company_extension_effect_operation_requires_event() FROM PUBLIC;

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_trigger
         WHERE tgrelid = 'company_extension_effect_operations'::regclass
           AND tgname = 'trg_company_extension_effect_operation_guard'
    ) OR NOT EXISTS (
        SELECT 1 FROM pg_trigger
         WHERE tgrelid = 'company_extension_effect_events'::regclass
           AND tgname = 'trg_company_extension_effect_event_guard'
    ) OR NOT EXISTS (
        SELECT 1 FROM pg_trigger
         WHERE tgrelid = 'company_extension_effect_operations'::regclass
           AND tgname = 'trg_company_extension_effect_operation_requires_event'
    ) THEN
        RAISE EXCEPTION 'extension effect ledger guards are missing';
    END IF;
END;
$$;
