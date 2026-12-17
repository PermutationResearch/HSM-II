-- Durable server-owned legal-action offers and exact command replay for
-- company_os.control.v2. Plaintext offer tokens never enter Postgres.

-- Composite identities make every downstream reference tenant-attested. The
-- principal UUID is included so an offer cannot pair one token with another
-- agent from the same company.
CREATE UNIQUE INDEX IF NOT EXISTS uq_company_principal_tokens_control_identity
    ON company_principal_tokens(company_id,id,principal_id);
CREATE UNIQUE INDEX IF NOT EXISTS uq_company_bead_outbox_control_identity
    ON company_bead_outbox_operations(company_id,task_id,id);

-- Serialize every future claim preparation on the canonical task row and
-- refuse a second unresolved/settled claim for the same external Bead. This
-- is a trigger rather than a partial unique index because historical
-- reconciliation rows can legitimately contain duplicates that must be
-- repaired with receipts rather than silently selected or rewritten.
CREATE OR REPLACE FUNCTION company_bead_outbox_single_live_claim_guard()
RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.operation <> 'claim' THEN
        RETURN NEW;
    END IF;
    PERFORM id
    FROM tasks
    WHERE company_id=NEW.company_id AND id=NEW.task_id
    FOR UPDATE;
    IF EXISTS (
        SELECT 1
        FROM company_bead_outbox_operations existing
        WHERE existing.company_id=NEW.company_id
          AND existing.task_id=NEW.task_id
          AND existing.bead_id=NEW.bead_id
          AND existing.operation='claim'
          AND existing.status <> 'refused'
    ) THEN
        RAISE EXCEPTION 'claim_operation_active';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER company_bead_outbox_single_live_claim_guard_trigger
BEFORE INSERT ON company_bead_outbox_operations
FOR EACH ROW EXECUTE FUNCTION company_bead_outbox_single_live_claim_guard();

CREATE TABLE company_control_action_offers (
    id                       UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id               UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    token_hash               TEXT NOT NULL UNIQUE,
    principal_token_id       UUID NOT NULL,
    principal_id             UUID NOT NULL,
    principal_snapshot       TEXT NOT NULL,
    work_id                  UUID NOT NULL,
    run_id                   UUID,
    operation                TEXT NOT NULL,
    operation_id             UUID,
    bead_id                  TEXT,
    terminal_generation      BIGINT NOT NULL,
    expected_versions        JSONB NOT NULL,
    input_contract           JSONB NOT NULL,
    issued_at                TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at               TIMESTAMPTZ NOT NULL,
    CONSTRAINT company_control_offer_task_fk
        FOREIGN KEY(company_id,work_id) REFERENCES tasks(company_id,id),
    CONSTRAINT company_control_offer_run_fk
        FOREIGN KEY(company_id,work_id,run_id)
        REFERENCES agent_runs(company_id,task_id,id),
    CONSTRAINT company_control_offer_principal_fk
        FOREIGN KEY(company_id,principal_token_id,principal_id)
        REFERENCES company_principal_tokens(company_id,id,principal_id),
    CONSTRAINT company_control_offer_operation_fk
        FOREIGN KEY(company_id,work_id,operation_id)
        REFERENCES company_bead_outbox_operations(company_id,task_id,id),
    CONSTRAINT company_control_offer_token_hash_chk
        CHECK (token_hash ~ '^[0-9a-f]{64}$'),
    CONSTRAINT company_control_offer_principal_chk
        CHECK (btrim(principal_snapshot) <> '' AND octet_length(principal_snapshot) <= 256),
    CONSTRAINT company_control_offer_operation_chk
        CHECK (operation IN ('claim_work','recover_or_reconcile','settle_work')),
    CONSTRAINT company_control_offer_bead_chk
        CHECK (bead_id IS NULL OR bead_id ~ '^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$'),
    CONSTRAINT company_control_offer_expiry_chk
        CHECK (expires_at > issued_at),
    CONSTRAINT company_control_offer_terminal_generation_chk
        CHECK (terminal_generation >= 0),
    CONSTRAINT company_control_offer_expected_versions_chk
        CHECK (jsonb_typeof(expected_versions) = 'object'
               AND pg_column_size(expected_versions) <= 65536),
    CONSTRAINT company_control_offer_input_contract_chk
        CHECK (jsonb_typeof(input_contract) = 'object'
               AND pg_column_size(input_contract) <= 65536),
    CONSTRAINT company_control_offer_claim_binding_chk
        CHECK (operation <> 'claim_work' OR (bead_id IS NOT NULL AND operation_id IS NULL)),
    CONSTRAINT company_control_offer_reconcile_binding_chk
        CHECK (operation <> 'recover_or_reconcile' OR operation_id IS NOT NULL),
    CONSTRAINT company_control_offer_settle_binding_chk
        CHECK (operation <> 'settle_work' OR (bead_id IS NOT NULL AND run_id IS NOT NULL))
);

CREATE INDEX idx_company_control_offers_scope
    ON company_control_action_offers(company_id,work_id,operation,expires_at DESC);
CREATE INDEX idx_company_control_offers_principal
    ON company_control_action_offers(company_id,principal_token_id,expires_at DESC);
CREATE UNIQUE INDEX uq_company_control_offers_control_identity
    ON company_control_action_offers(company_id,work_id,id);

CREATE TABLE company_control_commands (
    command_id          UUID PRIMARY KEY,
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    work_id             UUID NOT NULL,
    run_id              UUID,
    offer_id            UUID NOT NULL,
    idempotency_key     TEXT NOT NULL,
    request_hash        TEXT NOT NULL,
    operation           TEXT NOT NULL,
    operation_id        UUID,
    receipt_id          UUID,
    result              JSONB NOT NULL,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_control_command_task_fk
        FOREIGN KEY(company_id,work_id) REFERENCES tasks(company_id,id),
    CONSTRAINT company_control_command_run_fk
        FOREIGN KEY(company_id,work_id,run_id)
        REFERENCES agent_runs(company_id,task_id,id),
    CONSTRAINT company_control_command_offer_fk
        FOREIGN KEY(company_id,work_id,offer_id)
        REFERENCES company_control_action_offers(company_id,work_id,id),
    CONSTRAINT company_control_command_operation_fk
        FOREIGN KEY(company_id,work_id,operation_id)
        REFERENCES company_bead_outbox_operations(company_id,task_id,id),
    CONSTRAINT company_control_command_receipt_fk
        FOREIGN KEY(company_id,receipt_id) REFERENCES governance_events(company_id,id),
    CONSTRAINT company_control_command_offer_unique UNIQUE(offer_id),
    CONSTRAINT company_control_command_idempotency_unique UNIQUE(company_id,idempotency_key),
    CONSTRAINT company_control_command_request_hash_chk
        CHECK (request_hash ~ '^[0-9a-f]{64}$'),
    CONSTRAINT company_control_command_operation_chk
        CHECK (operation IN ('claim_work','recover_or_reconcile','settle_work')),
    CONSTRAINT company_control_command_idempotency_chk
        CHECK (btrim(idempotency_key) <> '' AND octet_length(idempotency_key) <= 256),
    CONSTRAINT company_control_command_result_object_chk
        CHECK (jsonb_typeof(result) = 'object'
               AND pg_column_size(result) <= 262144
               AND result->>'schema' = 'company_os.control.v2'),
    CONSTRAINT company_control_command_result_has_no_offer_token_chk
        CHECK (NOT jsonb_path_exists(result, '$.**.offer_token'))
);

CREATE INDEX idx_company_control_commands_operation
    ON company_control_commands(company_id,operation_id,created_at DESC);

CREATE OR REPLACE FUNCTION company_control_offer_guard()
RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'INSERT' THEN
        RETURN NEW;
    END IF;
    IF TG_OP = 'DELETE' THEN
        IF EXISTS (SELECT 1 FROM companies WHERE id=OLD.company_id) THEN
            RAISE EXCEPTION 'company control offers are append-only; deletion is forbidden';
        END IF;
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'company control offer identity is immutable';
END;
$$;

CREATE TRIGGER company_control_offer_guard_trigger
BEFORE INSERT OR UPDATE OR DELETE ON company_control_action_offers
FOR EACH ROW EXECUTE FUNCTION company_control_offer_guard();

CREATE OR REPLACE FUNCTION company_control_command_guard()
RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    bound company_control_action_offers%ROWTYPE;
    effect_created_at TIMESTAMPTZ;
BEGIN
    IF TG_OP = 'INSERT' THEN
        SELECT * INTO bound
        FROM company_control_action_offers
        WHERE id=NEW.offer_id
        FOR UPDATE;
        IF NOT FOUND
           OR bound.company_id IS DISTINCT FROM NEW.company_id
           OR bound.work_id IS DISTINCT FROM NEW.work_id
           OR bound.run_id IS DISTINCT FROM NEW.run_id
           OR bound.operation IS DISTINCT FROM NEW.operation THEN
            RAISE EXCEPTION 'company control command does not match its sealed offer';
        END IF;
        IF bound.operation = 'recover_or_reconcile'
           AND bound.operation_id IS DISTINCT FROM NEW.operation_id THEN
            RAISE EXCEPTION 'reconciliation command does not match its sealed operation';
        END IF;
        IF clock_timestamp() >= bound.expires_at THEN
            IF NEW.operation_id IS NOT NULL THEN
                SELECT created_at INTO effect_created_at
                FROM company_bead_outbox_operations
                WHERE id=NEW.operation_id
                  AND company_id=NEW.company_id
                  AND task_id=NEW.work_id;
                IF effect_created_at IS NULL OR effect_created_at >= bound.expires_at THEN
                    RAISE EXCEPTION 'company control offer expired before effect preparation';
                END IF;
            ELSE
                -- A no-effect outcome that crosses the expiry boundary is
                -- canonicalized here so the immutable command identity is
                -- reserved and every exact replay returns the same terminal
                -- ExpiredOffer denial. RETURNING passes this stored value back
                -- to the HTTP adapter.
                NEW.receipt_id := NULL;
                NEW.result := jsonb_set(
                    jsonb_set(
                        jsonb_set(
                            NEW.result,
                            '{status}',
                            '"denied"'::jsonb
                        ),
                        '{effect}',
                        '"no_effect"'::jsonb
                    ),
                    '{reason}',
                    jsonb_build_object(
                        'reason_type','denial',
                        'code','offer_expired',
                        'class','expired_offer',
                        'message','action offer expired; query for a fresh legal action',
                        'retry',jsonb_build_object('retryable',true)
                    )
                );
            END IF;
        END IF;
        IF NEW.result->>'command_id' IS DISTINCT FROM NEW.command_id::text
           OR NEW.result->>'company_id' IS DISTINCT FROM NEW.company_id::text
           OR NEW.result->>'work_id' IS DISTINCT FROM NEW.work_id::text
           OR NEW.result->>'run_id' IS DISTINCT FROM NEW.run_id::text
           OR NEW.result->>'operation_id' IS DISTINCT FROM NEW.operation_id::text
           OR NEW.result->>'receipt_id' IS DISTINCT FROM NEW.receipt_id::text THEN
            RAISE EXCEPTION 'company control command result identity mismatch';
        END IF;
        RETURN NEW;
    END IF;
    IF TG_OP = 'DELETE' THEN
        IF EXISTS (SELECT 1 FROM companies WHERE id=OLD.company_id) THEN
            RAISE EXCEPTION 'company control commands are append-only; deletion is forbidden';
        END IF;
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'company control command records are append-only';
END;
$$;

CREATE TRIGGER company_control_command_update_guard
BEFORE INSERT OR UPDATE OR DELETE ON company_control_commands
FOR EACH ROW EXECUTE FUNCTION company_control_command_guard();

-- Stage the canonical company-isolation policies without enabling enforcement
-- before the connection layer unconditionally sets app.current_company_id.
ALTER TABLE company_control_action_offers ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON company_control_action_offers
    USING (company_id=app_current_company_id())
    WITH CHECK (company_id=app_current_company_id());
ALTER TABLE company_control_action_offers DISABLE ROW LEVEL SECURITY;

ALTER TABLE company_control_commands ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON company_control_commands
    USING (company_id=app_current_company_id())
    WITH CHECK (company_id=app_current_company_id());
ALTER TABLE company_control_commands DISABLE ROW LEVEL SECURITY;

COMMENT ON TABLE company_control_action_offers IS
    'Server-owned expiring company_os.control.v2 legal actions; only token hashes are durable.';
COMMENT ON TABLE company_control_commands IS
    'Immutable exact command/result replay records for company_os.control.v2.';
